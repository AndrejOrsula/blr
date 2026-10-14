use blr::{
    BlError,
    domain::OperatorValue,
    import::{BlendImport, FbxImporter, GltfImporter, PlyImporter, UsdImporter},
};

fn asset_path() -> (tempfile::TempDir, std::path::PathBuf) {
    let directory = tempfile::tempdir().expect("temporary directory must be created");
    let path = directory.path().join("scene");
    std::fs::write(&path, b"asset").expect("temporary asset must be written");
    (directory, path)
}

fn assert_invalid_request(importer: &impl BlendImport, path: &std::path::Path, field: &str) {
    let error = importer
        .operator_request(path)
        .expect_err("invalid importer enum must fail preflight");
    assert!(matches!(error, BlError::ValueError(message) if message.contains(field)));
}

fn assert_request(importer: &impl BlendImport, path: &std::path::Path, module: &str, name: &str) {
    let request = importer
        .operator_request(path)
        .expect("valid importer options must produce a request");
    assert_eq!(request.operator().module(), module);
    assert_eq!(request.operator().name(), name);
    assert_eq!(
        request.arguments().get("filepath"),
        Some(&OperatorValue::Path(path.to_path_buf()))
    );
}

#[test]
fn fbx_import_color_tokens_validate_in_builder_and_request_paths() {
    for token in ["NONE", "SRGB", "LINEAR"] {
        let importer = FbxImporter::builder()
            .colors_type(token)
            .build()
            .expect("pinned FBX color token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "import_scene", "fbx");
        assert_eq!(
            importer.operator_arguments().get("colors_type"),
            Some(&OperatorValue::from(token))
        );
    }

    assert!(matches!(
        FbxImporter::builder()
            .colors_type("INVALID")
            .build(),
        Err(BlError::ValueError(message)) if message.contains("colors_type")
    ));
    let (_directory, path) = asset_path();
    let invalid = FbxImporter {
        colors_type: "INVALID".to_owned(),
        ..FbxImporter::default()
    };
    assert_invalid_request(&invalid, &path, "colors_type");
}

#[test]
fn gltf_import_enum_tokens_validate_in_builder_and_request_paths() {
    for token in ["SPEC", "COMPAT", "RAW"] {
        let importer = GltfImporter::builder()
            .export_import_convert_lighting_mode(token)
            .build()
            .expect("pinned glTF lighting token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "import_scene", "gltf");
        assert_eq!(
            importer
                .operator_arguments()
                .get("export_import_convert_lighting_mode"),
            Some(&OperatorValue::from(token))
        );
    }
    for token in ["NORMALS", "FLAT", "SMOOTH"] {
        let importer = GltfImporter::builder()
            .import_shading(token)
            .build()
            .expect("pinned glTF shading token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "import_scene", "gltf");
        assert_eq!(
            importer.operator_arguments().get("import_shading"),
            Some(&OperatorValue::from(token))
        );
    }
    for token in ["BLENDER", "TEMPERANCE", "FORTUNE"] {
        let importer = GltfImporter::builder()
            .bone_heuristic(token)
            .build()
            .expect("pinned glTF bone token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "import_scene", "gltf");
        assert_eq!(
            importer.operator_arguments().get("bone_heuristic"),
            Some(&OperatorValue::from(token))
        );
    }

    assert!(matches!(
        GltfImporter::builder().import_shading("INVALID").build(),
        Err(BlError::ValueError(message)) if message.contains("import_shading")
    ));
    assert!(matches!(
        GltfImporter::builder()
            .export_import_convert_lighting_mode("INVALID")
            .build(),
        Err(BlError::ValueError(message)) if message.contains("export_import_convert_lighting_mode")
    ));
    assert!(matches!(
        GltfImporter::builder().bone_heuristic("INVALID").build(),
        Err(BlError::ValueError(message)) if message.contains("bone_heuristic")
    ));

    let (_directory, path) = asset_path();
    for invalid in [
        GltfImporter {
            import_shading: "INVALID".to_owned(),
            ..GltfImporter::default()
        },
        GltfImporter {
            export_import_convert_lighting_mode: "INVALID".to_owned(),
            ..GltfImporter::default()
        },
        GltfImporter {
            bone_heuristic: "INVALID".to_owned(),
            ..GltfImporter::default()
        },
    ] {
        let field = if invalid.import_shading == "INVALID" {
            "import_shading"
        } else if invalid.export_import_convert_lighting_mode == "INVALID" {
            "export_import_convert_lighting_mode"
        } else {
            "bone_heuristic"
        };
        assert_invalid_request(&invalid, &path, field);
    }
}

#[test]
fn usd_import_enum_tokens_validate_in_builder_and_request_paths() {
    for token in ["MAKE_UNIQUE", "REFERENCE_EXISTING"] {
        let importer = UsdImporter::builder()
            .mtl_name_collision_mode(token)
            .build()
            .expect("pinned USD material token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "wm", "usd_import");
        assert_eq!(
            importer.operator_arguments().get("mtl_name_collision_mode"),
            Some(&OperatorValue::from(token))
        );
    }
    for token in ["IMPORT_NONE", "IMPORT_PACK", "IMPORT_COPY"] {
        let importer = UsdImporter::builder()
            .import_textures_mode(token)
            .build()
            .expect("pinned USD texture token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "wm", "usd_import");
        assert_eq!(
            importer.operator_arguments().get("import_textures_mode"),
            Some(&OperatorValue::from(token))
        );
    }
    for token in ["USE_EXISTING", "OVERWRITE"] {
        let importer = UsdImporter::builder()
            .tex_name_collision_mode(token)
            .build()
            .expect("pinned USD texture collision token must build");
        let (_directory, path) = asset_path();
        assert_request(&importer, &path, "wm", "usd_import");
        assert_eq!(
            importer.operator_arguments().get("tex_name_collision_mode"),
            Some(&OperatorValue::from(token))
        );
    }

    assert!(matches!(
        UsdImporter::builder().mtl_name_collision_mode("INVALID").build(),
        Err(BlError::ValueError(message)) if message.contains("mtl_name_collision_mode")
    ));
    assert!(matches!(
        UsdImporter::builder().import_textures_mode("INVALID").build(),
        Err(BlError::ValueError(message)) if message.contains("import_textures_mode")
    ));
    assert!(matches!(
        UsdImporter::builder().tex_name_collision_mode("INVALID").build(),
        Err(BlError::ValueError(message)) if message.contains("tex_name_collision_mode")
    ));

    let (_directory, path) = asset_path();
    for invalid in [
        UsdImporter {
            mtl_name_collision_mode: "INVALID".to_owned(),
            ..UsdImporter::default()
        },
        UsdImporter {
            import_textures_mode: "INVALID".to_owned(),
            ..UsdImporter::default()
        },
        UsdImporter {
            tex_name_collision_mode: "INVALID".to_owned(),
            ..UsdImporter::default()
        },
    ] {
        let field = if invalid.mtl_name_collision_mode == "INVALID" {
            "mtl_name_collision_mode"
        } else if invalid.import_textures_mode == "INVALID" {
            "import_textures_mode"
        } else {
            "tex_name_collision_mode"
        };
        assert_invalid_request(&invalid, &path, field);
    }
}

#[test]
fn ply_importer_axis_and_color_invariants_remain_validated() {
    let (_directory, path) = asset_path();
    let invalid_axes = PlyImporter::builder()
        .forward_axis(blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegZ))
        .up_axis(blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::PosZ))
        .build();
    assert!(
        invalid_axes.is_err(),
        "shared base axis must fail in builder"
    );
    let invalid_direct = PlyImporter {
        forward_axis: blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::NegZ),
        up_axis: blr::enums::AxisEnum::from(blr::enums::DirectionXYZ::PosZ),
        ..PlyImporter::default()
    };
    assert_invalid_request(&invalid_direct, &path, "axis pair");

    for token in ["NONE", "SRGB", "LINEAR"] {
        let importer = PlyImporter::builder()
            .import_colors(token)
            .build()
            .expect("pinned PLY color token must build");
        assert_request(&importer, &path, "wm", "ply_import");
    }
}
