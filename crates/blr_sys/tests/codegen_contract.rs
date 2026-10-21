//! Focused negative tests for the repository-only RNA/codegen tooling.

#[path = "support/provenance.rs"]
mod provenance;

use std::{
    env, fs,
    panic::{AssertUnwindSafe, catch_unwind},
    path::PathBuf,
    process::Command,
    time::{SystemTime, UNIX_EPOCH},
};

/// Match the repository's interpreter selection. The Blender image exposes its
/// bundled interpreter through `PYO3_PYTHON` and has no `python3` on PATH.
fn python_bin() -> std::ffi::OsString {
    env::var_os("PYO3_PYTHON").unwrap_or_else(|| std::ffi::OsString::from("python3"))
}

#[test]
fn dump_rna_rejects_bad_arguments_before_import_or_output_claim() {
    let fixture = fixture_dir("dump_arguments");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    let marker = fixture.join("bpy-imported");
    fs::write(
        modules.join("bpy.py"),
        "import os\nfrom pathlib import Path\nPath(os.environ['BLR_FAKE_BPY_MARKER']).write_text('imported')\nclass App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy import marker");
    let output = fixture.join("rna.json");
    fs::write(&output, b"sentinel").expect("write sentinel output");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    for extra_args in [
        vec!["--chek", output.to_str().unwrap()],
        vec![output.to_str().unwrap(), "extra"],
        vec!["--help", "--help"],
        vec!["--"],
    ] {
        let result = Command::new(python_bin())
            .env("PYTHONPATH", &modules)
            .env("BLR_FAKE_BPY_MARKER", &marker)
            .arg(&script)
            .args(&extra_args)
            .output()
            .expect("spawn dump_rna.py with invalid arguments");
        assert!(
            !result.status.success(),
            "dump_rna.py accepted invalid arguments {extra_args:?}"
        );
        assert!(
            !marker.exists(),
            "dump_rna.py imported bpy before rejecting {extra_args:?}"
        );
        assert_eq!(
            fs::read(&output).expect("read sentinel output"),
            b"sentinel",
            "dump_rna.py changed the existing output for {extra_args:?}"
        );
    }

    fs::write(
        modules.join("_rna_info.py"),
        "def BuildRNAInfo():\n    return ({}, {}, {}, None)\n",
    )
    .expect("write empty fake RNA info");
    let option_named_output = fixture.join("-rna.json");
    let result = Command::new(python_bin())
        .env("PYTHONPATH", &modules)
        .env("BLR_FAKE_BPY_MARKER", &marker)
        .current_dir(&fixture)
        .arg(&script)
        .args(["--", "-rna.json"])
        .output()
        .expect("spawn dump_rna.py with an option-shaped output path");
    assert!(
        result.status.success(),
        "dump_rna.py rejected an output path after --:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        option_named_output.is_file(),
        "output path after -- was not used"
    );

    let _ = fs::remove_dir_all(&fixture);
}

fn fixture_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch")
        .as_nanos();
    let path = env::temp_dir().join(format!("blr_sys_{label}_{}_{}", std::process::id(), nonce));
    fs::create_dir(&path).expect("create isolated codegen fixture directory");
    path
}

fn provenance_fixture(path: &std::path::Path, output_path: &str, classes: &str) {
    fs::create_dir_all(path.join("generated")).expect("create fixture generated directory");
    fs::create_dir_all(path.join("schema")).expect("create fixture schema directory");
    fs::create_dir_all(path.join("tools")).expect("create fixture tools directory");
    fs::write(path.join("schema/rna_5_2.json"), b"fixture").expect("write fixture schema");
    fs::write(path.join("tools/build_schema_ir.py"), b"fixture").expect("write fixture provider");
    // Keep the fixture lexically valid so output-bound tests exercise the
    // semantic parser rather than a text/regex shortcut.
    let output = b"pub mod bpy { pub fn data() {} pub fn context() {} pub mod types {} }\n";
    fs::write(path.join("generated/blr.rs"), output).expect("write fixture output");
    let manifest = format!(
        r#"{{
  "manifest_version": 1,
  "blender": "5.2.2",
  "schema": {{"path": "schema/rna_5_2.json", "sha256": "{hash}"}},
  "provider": {{"path": "tools/build_schema_ir.py", "sha256": "{hash}"}},
  "generator": {{"repository": "https://github.com/AndrejOrsula/pyo3_bindgen", "revision": "{revision}"}},
  "pyo3_version": "0.29.3",
  "flags": ["--no-inherent-forwarders"],
  "ir": {{"schema_version": 1}},
  "output": {{"path": "{output_path}", "sha256": "{output_hash}", "bytes": 70, "counts": {{"classes": {classes}, "enums": 0, "module_anchors": 2, "operators_dropped": 0}}}}
}}"#,
        hash = "0".repeat(64),
        output_hash = "1e7498b3f3d6efa11a4ec9c1a134135122fad249349bee47558e03750f5abc99",
        revision = "0".repeat(40),
    );
    fs::write(path.join("generated/provenance.json"), manifest).expect("write fixture manifest");
}

fn schema_count_fixture(path: &std::path::Path, types_count: &str) {
    fs::create_dir_all(path.join("generated")).expect("create fixture generated directory");
    fs::create_dir_all(path.join("schema")).expect("create fixture schema directory");
    fs::create_dir_all(path.join("tools")).expect("create fixture tools directory");
    let schema = format!(
        r#"{{
  "blender_version": [5, 2, 2],
  "blender_version_string": "5.2.2 LTS",
  "types": {{}},
  "operators": {{}},
  "counts": {{"types": {types_count}, "operators": 0, "functions": 0, "functions_on_types": 0, "function_args_total": 0, "operator_args_total": 0, "properties_total": 0, "enum_properties": 0, "typed_pointer_props": 0, "max_inheritance_depth": 0}}
}}"#
    );
    fs::write(path.join("schema/rna_5_2.json"), schema).expect("write schema count fixture");
    fs::write(path.join("tools/build_schema_ir.py"), b"fixture").expect("write fixture provider");
    fs::write(path.join("generated/blr.rs"), b"fixture").expect("write fixture output");
    let schema_hash = provenance::sha256_file(&path.join("schema/rna_5_2.json"));
    let provider_hash = provenance::sha256_file(&path.join("tools/build_schema_ir.py"));
    let manifest = format!(
        r#"{{
  "manifest_version": 1,
  "blender": "5.2.2",
  "schema": {{"path": "schema/rna_5_2.json", "sha256": "{schema_hash}"}},
  "provider": {{"path": "tools/build_schema_ir.py", "sha256": "{provider_hash}"}},
  "generator": {{"repository": "https://github.com/AndrejOrsula/pyo3_bindgen", "revision": "{revision}"}},
  "pyo3_version": "0.29.3",
  "flags": ["--no-inherent-forwarders"],
  "ir": {{"schema_version": 1}},
  "output": {{"path": "generated/blr.rs", "sha256": "{hash}", "bytes": 7, "counts": {{"classes": 0, "enums": 0, "module_anchors": 0, "operators_dropped": 0}}}}
}}"#,
        hash = "0".repeat(64),
        revision = "0".repeat(40),
    );
    fs::write(path.join("generated/provenance.json"), manifest).expect("write fixture manifest");
}

#[test]
fn dump_rna_fails_when_type_properties_cannot_be_introspected() {
    let fixture = fixture_dir("dump_failure");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    fs::write(
        modules.join("_rna_info.py"),
        "class Broken:\n    identifier = 'Broken'\n    base = None\n    nested = None\n    functions = []\n    @property\n    def properties(self):\n        raise RuntimeError('properties unavailable')\ndef BuildRNAInfo():\n    return ({'Broken': Broken()}, {}, {}, None)\n",
    )
    .expect("write fake RNA provider");
    let output = fixture.join("rna.json");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    let old_pythonpath = env::var_os("PYTHONPATH");
    let mut pythonpath = modules.as_os_str().to_os_string();
    if let Some(previous) = &old_pythonpath {
        pythonpath.push(":");
        pythonpath.push(previous);
    }
    let result = Command::new(python_bin())
        .env("PYTHONPATH", pythonpath)
        .arg(script)
        .arg(&output)
        .output()
        .expect("spawn dump_rna.py with fake bpy modules");
    if let Some(previous) = old_pythonpath {
        assert_eq!(env::var_os("PYTHONPATH"), Some(previous));
    }
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        !result.status.success(),
        "dump_rna.py accepted a property introspection failure:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        !output.exists(),
        "dump_rna.py wrote an output after property introspection failed"
    );
}

#[test]
fn dump_rna_fails_when_required_property_field_is_missing() {
    let fixture = fixture_dir("dump_property_field");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    fs::write(
        modules.join("_rna_info.py"),
        "class Property:\n    identifier = 'value'\nclass Broken:\n    identifier = 'Broken'\n    base = None\n    nested = None\n    functions = []\n    properties = [Property()]\ndef BuildRNAInfo():\n    return ({'Broken': Broken()}, {}, {}, None)\n",
    )
    .expect("write fake RNA provider");
    let output = fixture.join("rna.json");
    fs::write(&output, b"sentinel").expect("write sentinel output");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    let result = Command::new(python_bin())
        .env("PYTHONPATH", &modules)
        .arg(script)
        .arg(&output)
        .output()
        .expect("spawn dump_rna.py with a missing property field");
    let contents = fs::read(&output).expect("read sentinel output");
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        !result.status.success(),
        "dump_rna.py accepted a missing required property field:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(contents, b"sentinel", "failed dump replaced the old output");
}

#[test]
fn dump_rna_fails_when_required_function_field_is_missing() {
    let fixture = fixture_dir("dump_function_field");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    fs::write(
        modules.join("_rna_info.py"),
        "class Function:\n    identifier = 'missing_classmethod'\n    args = []\nclass Broken:\n    identifier = 'Broken'\n    module_name = 'bpy.types'\n    base = None\n    nested = None\n    functions = [Function()]\n    properties = []\ndef BuildRNAInfo():\n    return ({'Broken': Broken()}, {}, {}, None)\n",
    )
    .expect("write fake RNA provider");
    let output = fixture.join("rna.json");
    fs::write(&output, b"sentinel").expect("write sentinel output");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    let result = Command::new(python_bin())
        .env("PYTHONPATH", &modules)
        .arg(script)
        .arg(&output)
        .output()
        .expect("spawn dump_rna.py with a missing function field");
    let contents = fs::read(&output).expect("read sentinel output");
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        !result.status.success(),
        "dump_rna.py accepted a missing required function field:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(contents, b"sentinel", "failed dump replaced the old output");
}

/// When `bpy` exposes no script path for `_rna_info`, the dumper falls back to the configured
/// Blender source tree instead of a hard-coded path outside the documented layout.
#[test]
fn dump_rna_falls_back_to_the_configured_blender_source_tree() {
    let fixture = fixture_dir("dump_source_fallback");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    // A plain module, so `import bpy.utils` fails and only the source-tree fallback remains.
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    let source_tree = fixture.join("blender source");
    let source_modules = source_tree.join("scripts").join("modules");
    fs::create_dir_all(&source_modules).expect("create fake Blender scripts/modules");
    fs::write(
        source_modules.join("_rna_info.py"),
        "def BuildRNAInfo():\n    return ({}, {}, {}, None)\n",
    )
    .expect("write fake RNA provider into the source tree");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");
    let dump = |output: &std::path::Path, source_dir: Option<&std::path::Path>| {
        let mut command = Command::new(python_bin());
        command
            .env("PYTHONPATH", &modules)
            .env_remove("BLR_BLENDER_SOURCE_DIR");
        if let Some(source_dir) = source_dir {
            command.env("BLR_BLENDER_SOURCE_DIR", source_dir);
        }
        command
            .arg(&script)
            .arg(output)
            .output()
            .expect("spawn dump_rna.py with fake bpy modules")
    };

    let unconfigured_output = fixture.join("unconfigured.json");
    let unconfigured = dump(&unconfigured_output, None);
    let configured_output = fixture.join("configured.json");
    let configured = dump(&configured_output, Some(&source_tree));
    let unconfigured_written = unconfigured_output.exists();
    let configured_json = fs::read_to_string(&configured_output);
    let _ = fs::remove_dir_all(&fixture);

    let unconfigured_stderr = String::from_utf8_lossy(&unconfigured.stderr);
    assert!(
        !unconfigured.status.success() && unconfigured_stderr.contains("BLR_BLENDER_SOURCE_DIR"),
        "dump_rna.py must name BLR_BLENDER_SOURCE_DIR when _rna_info is unavailable \
         ({}):\n{unconfigured_stderr}",
        unconfigured.status,
    );
    assert!(
        !unconfigured_written,
        "a failed import must not write an output"
    );
    assert!(
        configured.status.success()
            && String::from_utf8_lossy(&configured.stdout).contains("=== RNA DUMP OK"),
        "dump_rna.py did not use $BLR_BLENDER_SOURCE_DIR/scripts/modules ({}):\n{}",
        configured.status,
        String::from_utf8_lossy(&configured.stderr),
    );
    let configured_json = configured_json.expect("read the configured dump");
    assert!(
        configured_json.contains("\"blender_version_string\": \"5.2.0 LTS\""),
        "configured dump lacks the fake Blender version:\n{configured_json}"
    );
}

#[test]
fn dump_rna_fails_on_duplicate_type_identifiers() {
    let fixture = fixture_dir("dump_duplicate_type");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    fs::write(
        modules.join("_rna_info.py"),
        "class Type:\n    identifier = 'Duplicate'\n    base = None\n    nested = None\n    module_name = 'bpy.types'\n    functions = []\n    properties = []\ndef BuildRNAInfo():\n    return ({'first': Type(), 'second': Type()}, {}, {}, None)\n",
    )
    .expect("write fake RNA provider");
    let output = fixture.join("rna.json");
    fs::write(&output, b"sentinel").expect("write sentinel output");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    let result = Command::new(python_bin())
        .env("PYTHONPATH", &modules)
        .arg(script)
        .arg(&output)
        .output()
        .expect("spawn dump_rna.py with duplicate type identifiers");
    let contents = fs::read(&output).expect("read sentinel output");
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        !result.status.success(),
        "dump_rna.py accepted duplicate type identifiers:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(contents, b"sentinel", "failed dump replaced the old output");
}

#[test]
fn dump_rna_fails_on_duplicate_operator_identifiers() {
    let fixture = fixture_dir("dump_duplicate_operator");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    fs::write(
        modules.join("_rna_info.py"),
        "class Operator:\n    identifier = 'duplicate.operator'\n    module_name = 'bpy.ops'\n    args = []\ndef BuildRNAInfo():\n    return ({}, {}, {'first': Operator(), 'second': Operator()}, None)\n",
    )
    .expect("write fake RNA provider");
    let output = fixture.join("rna.json");
    fs::write(&output, b"sentinel").expect("write sentinel output");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    let result = Command::new(python_bin())
        .env("PYTHONPATH", &modules)
        .arg(script)
        .arg(&output)
        .output()
        .expect("spawn dump_rna.py with duplicate operator identifiers");
    let contents = fs::read(&output).expect("read sentinel output");
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        !result.status.success(),
        "dump_rna.py accepted duplicate operator identifiers:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(contents, b"sentinel", "failed dump replaced the old output");
}

#[test]
fn dump_rna_fails_when_function_registry_count_diverges() {
    let fixture = fixture_dir("dump_function_count");
    let modules = fixture.join("modules");
    fs::create_dir(&modules).expect("create fake Python module directory");
    fs::write(
        modules.join("bpy.py"),
        "class App:\n    version = (5, 2, 0)\n    version_string = '5.2.0 LTS'\napp = App()\n",
    )
    .expect("write fake bpy module");
    fs::write(
        modules.join("_rna_info.py"),
        "class Function:\n    identifier = 'method'\n    is_classmethod = False\n    args = []\n    return_values = []\nclass Type:\n    identifier = 'Type'\n    base = None\n    nested = None\n    module_name = 'bpy.types'\n    functions = [Function()]\n    properties = []\ndef BuildRNAInfo():\n    return ({'type': Type()}, {}, {}, None)\n",
    )
    .expect("write fake RNA provider");
    let output = fixture.join("rna.json");
    fs::write(&output, b"sentinel").expect("write sentinel output");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");

    let result = Command::new(python_bin())
        .env("PYTHONPATH", &modules)
        .arg(script)
        .arg(&output)
        .output()
        .expect("spawn dump_rna.py with divergent function totals");
    let contents = fs::read(&output).expect("read sentinel output");
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        !result.status.success(),
        "dump_rna.py accepted divergent function totals:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(contents, b"sentinel", "failed dump replaced the old output");
}

fn run_provider_fixture(label: &str, rna: &str) -> (bool, Vec<u8>) {
    let fixture = fixture_dir(label);
    let input = fixture.join("rna.json");
    let output = fixture.join("schema_ir.json");
    fs::write(&input, rna).expect("write RNA provider fixture");
    fs::write(&output, b"sentinel").expect("write sentinel IR output");
    let provider = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/build_schema_ir.py");
    let result = Command::new(python_bin())
        .arg(provider)
        .arg("--allow-absent-used-types")
        .arg(&input)
        .arg(&output)
        .output()
        .expect("spawn build_schema_ir.py with malformed RNA");
    let contents = fs::read(&output).expect("read sentinel IR output");
    let _ = fs::remove_dir_all(&fixture);
    (result.status.success(), contents)
}

fn minimal_valid_rna() -> String {
    r#"{"blender_version":[5,2,0],"blender_version_string":"5.2.0 LTS","counts":{"types":1,"operators":0,"functions":0,"functions_on_types":0,"function_args_total":0,"operator_args_total":0,"properties_total":0,"enum_properties":0,"typed_pointer_props":0,"max_inheritance_depth":0},"types":{"Camera":{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[]}},"operators":{}}"#
        .to_owned()
}

fn minimal_rna_with_property_reference(field: &str, target: &str) -> String {
    let (property_type, fixed_type, collection_srna, typed_pointer_props) = match field {
        "fixed_type" => ("pointer", format!(r#""{target}""#), "null".to_owned(), 1),
        "collection_srna" => ("collection", "null".to_owned(), format!(r#""{target}""#), 0),
        other => panic!("unsupported property reference fixture field: {other}"),
    };
    format!(
        r#"{{"blender_version":[5,2,0],"blender_version_string":"5.2.0 LTS","counts":{{"types":1,"operators":0,"functions":0,"functions_on_types":0,"function_args_total":0,"operator_args_total":0,"properties_total":1,"enum_properties":0,"typed_pointer_props":{typed_pointer_props},"max_inheritance_depth":0}},"types":{{"Camera":{{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[{{"identifier":"target","type":"{property_type}","subtype":"","is_array":false,"array_length":0,"array_dimensions":[],"is_readonly":true,"is_required":true,"is_never_none":false,"is_argument_optional":false,"default_str":"","fixed_type":{fixed_type},"collection_srna":{collection_srna}}}]}}}},"operators":{{}}}}"#
    )
}

fn minimal_rna_with_nested_reference(target: &str) -> String {
    minimal_valid_rna().replace("\"nested\":null", &format!(r#""nested":"{target}""#))
}

fn minimal_rna_with_reduced_away_pointer() -> String {
    r#"{"blender_version":[5,2,0],"blender_version_string":"5.2.0 LTS","counts":{"types":2,"operators":0,"functions":0,"functions_on_types":0,"function_args_total":0,"operator_args_total":0,"properties_total":1,"enum_properties":0,"typed_pointer_props":1,"max_inheritance_depth":0},"types":{"Camera":{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[{"identifier":"target","type":"pointer","subtype":"","is_array":false,"array_length":0,"array_dimensions":[],"is_readonly":true,"is_required":true,"is_never_none":false,"is_argument_optional":false,"default_str":"","fixed_type":"ReducedAway","collection_srna":null}]},"ReducedAway":{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[]}},"operators":{}}"#
        .to_owned()
}

fn run_provider_fixture_without_escape(label: &str, rna: &str) -> (bool, Vec<u8>) {
    let fixture = fixture_dir(label);
    let input = fixture.join("rna.json");
    let output = fixture.join("schema_ir.json");
    fs::write(&input, rna).expect("write RNA provider fixture");
    fs::write(&output, b"sentinel").expect("write sentinel IR output");
    let provider = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/build_schema_ir.py");
    let result = Command::new(python_bin())
        .env("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES", "1")
        .arg(provider)
        .arg(&input)
        .arg(&output)
        .output()
        .expect("spawn build_schema_ir.py without an explicit synthetic escape");
    let contents = fs::read(&output).expect("read sentinel IR output");
    let _ = fs::remove_dir_all(&fixture);
    (result.status.success(), contents)
}

#[test]
fn provider_fails_when_required_property_field_is_missing() {
    let (success, contents) = run_provider_fixture(
        "provider_property_field",
        r#"{"types":{"Camera":{"bases":[],"properties":[{"identifier":"value","type":"int"}],"functions":[]}},"operators":{}}"#,
    );
    assert!(!success, "provider accepted a missing RNA property field");
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_fails_when_required_function_field_is_missing() {
    let (success, contents) = run_provider_fixture(
        "provider_function_field",
        r#"{"types":{"Camera":{"bases":[],"properties":[],"functions":[{"identifier":"broken","is_classmethod":false,"args":[]}] }},"operators":{}}"#,
    );
    assert!(!success, "provider accepted a missing RNA function field");
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_accepts_synthetic_schema_only_with_explicit_argument() {
    let (success, contents) =
        run_provider_fixture("provider_explicit_escape", &minimal_valid_rna());
    assert!(success, "explicit synthetic provider mode failed");
    assert_ne!(contents, b"sentinel", "provider did not emit synthetic IR");
}

#[test]
fn provider_rejects_enum_names_outside_the_pinned_ascii_mirror() {
    let rna = r#"{"blender_version":[5,2,0],"blender_version_string":"5.2.0 LTS","counts":{"types":1,"operators":0,"functions":0,"functions_on_types":0,"function_args_total":0,"operator_args_total":0,"properties_total":1,"enum_properties":1,"typed_pointer_props":0,"max_inheritance_depth":0},"types":{"Camera":{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[{"identifier":"test_enum","type":"enum","subtype":"","is_array":false,"array_length":0,"array_dimensions":[],"is_readonly":false,"is_required":false,"is_never_none":false,"is_argument_optional":false,"default_str":"","fixed_type":null,"collection_srna":null,"is_enum_flag":false,"enum_items":[["café","café","",0,0]]}] }},"operators":{}}"#;
    let (success, contents) = run_provider_fixture("provider_unicode_enum", rna);
    assert!(
        !success,
        "provider silently accepted an unsupported Unicode enum name"
    );
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[cfg(unix)]
#[test]
fn provider_reserved_output_preserves_the_reserved_inode() {
    let temp = provenance::SecureTempDir::new("provider_reserved_output");
    let input = temp.create_file("rna.json");
    fs::write(input.path(), minimal_valid_rna()).expect("write reserved RNA input");
    let output = temp.create_file("schema_ir.json");
    let provider = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/build_schema_ir.py");
    let result = Command::new(python_bin())
        .arg(provider)
        .arg("--allow-absent-used-types")
        .arg("--reserved-output")
        .arg(input.path())
        .arg(output.path())
        .output()
        .expect("spawn provider with a reserved IR output");
    assert!(
        result.status.success(),
        "provider failed in reserved-output mode:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    output.assert_path_identity();
    assert_ne!(
        fs::read(output.path()).expect("read reserved IR output"),
        Vec::<u8>::new(),
        "provider emitted no reserved IR bytes"
    );
}

#[test]
fn provider_ignores_ambient_synthetic_escape() {
    let (success, contents) =
        run_provider_fixture_without_escape("provider_ambient_escape", &minimal_valid_rna());
    assert!(!success, "provider accepted an ambient synthetic escape");
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_unknown_top_level_schema_keys() {
    let rna = minimal_valid_rna().replace("\"types\":{", "\"unexpected\":null,\"types\":{");
    let (success, contents) = run_provider_fixture("provider_top_level_key", &rna);
    assert!(!success, "provider accepted an unknown RNA schema key");
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_malformed_top_level_schema_version() {
    let rna =
        minimal_valid_rna().replace("\"blender_version\":[5,2,0]", "\"blender_version\":[5,2]");
    let (success, contents) = run_provider_fixture("provider_top_level_version", &rna);
    assert!(
        !success,
        "provider accepted a malformed Blender version envelope"
    );
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_divergent_top_level_schema_counts() {
    let rna = minimal_valid_rna().replace("\"types\":1", "\"types\":2");
    let (success, contents) = run_provider_fixture("provider_top_level_count", &rna);
    assert!(!success, "provider accepted a divergent RNA schema count");
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_unknown_base_before_surface_reduction() {
    let rna = minimal_valid_rna().replace(
        "\"base\":null,\"bases\":[]",
        "\"base\":\"Missing\",\"bases\":[\"Missing\"]",
    );
    let (success, contents) = run_provider_fixture("provider_unknown_base", &rna);
    assert!(
        !success,
        "provider silently dropped an unknown base reference"
    );
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_unknown_fixed_type_before_surface_reduction() {
    let rna = minimal_rna_with_property_reference("fixed_type", "MissingType");
    let (success, contents) = run_provider_fixture("provider_unknown_fixed_type", &rna);
    assert!(
        !success,
        "provider silently degraded an unknown fixed_type reference"
    );
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_unknown_collection_srna_before_surface_reduction() {
    let rna = minimal_rna_with_property_reference("collection_srna", "MissingType");
    let (success, contents) = run_provider_fixture("provider_unknown_collection_srna", &rna);
    assert!(
        !success,
        "provider silently degraded an unknown collection_srna reference"
    );
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_rejects_unknown_nested_before_surface_reduction() {
    let rna = minimal_rna_with_nested_reference("MissingType");
    let (success, contents) = run_provider_fixture("provider_unknown_nested", &rna);
    assert!(
        !success,
        "provider silently dropped an unknown nested reference"
    );
    assert_eq!(contents, b"sentinel", "failed provider replaced the old IR");
}

#[test]
fn provider_degrades_known_reduced_away_reference_to_any() {
    let (success, contents) = run_provider_fixture(
        "provider_reduced_away_reference",
        &minimal_rna_with_reduced_away_pointer(),
    );
    assert!(success, "provider rejected a known full-schema reference");
    let ir = String::from_utf8(contents).expect("provider emitted UTF-8 IR");
    assert!(
        ir.contains("\"py_type\": \"Any\""),
        "known target omitted by reachability reduction did not degrade to Any"
    );
    assert!(
        !ir.contains("bpy.types.ReducedAway"),
        "reduced-away type leaked into emitted IR"
    );
}

fn minimal_rna_with_type_order(names: [&str; 2]) -> String {
    let types = names
        .iter()
        .map(|name| {
            format!(
                r#""{name}":{{"module":"bpy.types","base":null,"bases":[],"nested":null,"n_functions":0,"functions":[],"properties":[{{"identifier":"mode","type":"enum","subtype":"","is_array":false,"array_length":0,"array_dimensions":[],"is_readonly":false,"is_required":false,"is_never_none":false,"is_argument_optional":false,"default_str":"","fixed_type":null,"collection_srna":null,"is_enum_flag":false,"enum_items":[["SECOND","Second","",0,0],["FIRST","First","",1,1]]}}]}}"#
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    format!(
        r#"{{"blender_version":[5,2,0],"blender_version_string":"5.2.0 LTS","counts":{{"types":2,"operators":2,"functions":0,"functions_on_types":0,"function_args_total":0,"operator_args_total":0,"properties_total":2,"enum_properties":2,"typed_pointer_props":0,"max_inheritance_depth":0}},"types":{{{types}}},"operators":{{"{}":{{"module":"bpy.ops","n_args":0,"args":[]}},"{}":{{"module":"bpy.ops","n_args":0,"args":[]}}}}}}"#,
        if names[0] < names[1] {
            "MESH_OT_alpha"
        } else {
            "MESH_OT_zeta"
        },
        if names[0] < names[1] {
            "MESH_OT_zeta"
        } else {
            "MESH_OT_alpha"
        },
    )
}

/// JSON object key order is not data: two dumps that differ only in the order of their `types` and
/// `operators` keys must reduce to byte-identical IR (so the generator, which reads only the IR,
/// emits identical bindings), with classes in key order and array order (enum items) preserved.
#[test]
fn provider_ir_is_independent_of_object_key_order() {
    let (sorted_success, sorted_ir) = run_provider_fixture(
        "provider_key_order_sorted",
        &minimal_rna_with_type_order(["Action", "Camera"]),
    );
    let (reversed_success, reversed_ir) = run_provider_fixture(
        "provider_key_order_reversed",
        &minimal_rna_with_type_order(["Camera", "Action"]),
    );
    assert!(
        sorted_success && reversed_success,
        "provider rejected the key-order fixtures"
    );
    assert_eq!(
        String::from_utf8(sorted_ir.clone()).expect("provider emitted UTF-8 IR"),
        String::from_utf8(reversed_ir).expect("provider emitted UTF-8 IR"),
        "reordered RNA object keys changed the emitted IR"
    );
    let ir = String::from_utf8(sorted_ir).expect("provider emitted UTF-8 IR");
    let action = ir
        .find("\"bpy.types.Action\"")
        .expect("Action class emitted");
    let camera = ir
        .find("\"bpy.types.Camera\"")
        .expect("Camera class emitted");
    assert!(action < camera, "classes are not emitted in key order");
    let second = ir.find("SECOND").expect("enum item SECOND emitted");
    let first = ir.find("FIRST").expect("enum item FIRST emitted");
    assert!(second < first, "enum item array order was not preserved");
}

#[test]
fn provenance_rejects_boolean_or_float_schema_counts() {
    for (label, value) in [("bool", "true"), ("float", "1.0")] {
        let fixture = fixture_dir(&format!("schema_count_{label}"));
        schema_count_fixture(&fixture, value);
        let result = catch_unwind(AssertUnwindSafe(|| {
            let provenance = provenance::load(&fixture);
            provenance.assert_inputs_fresh();
        }));
        let _ = fs::remove_dir_all(&fixture);
        assert!(
            result.is_err(),
            "provenance accepted a non-integer schema count ({label})"
        );
    }
}

#[test]
fn provenance_rejects_boolean_or_float_ir_schema_version() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let provenance = provenance::load(&root);
    let temp = provenance::SecureTempDir::new("ir_version");
    let ir = temp.create_file("schema_ir.json");
    for (label, version) in [("bool", "true"), ("float", "1.0")] {
        fs::write(
            ir.path(),
            format!(r#"{{"schema_version":{version},"schema":{{}}}}"#),
        )
        .expect("write IR version fixture");
        let result = catch_unwind(AssertUnwindSafe(|| provenance.assert_ir_bound(ir.path())));
        assert!(
            result.is_err(),
            "provenance accepted a non-integer IR schema version ({label})"
        );
    }
}

#[test]
fn provenance_rejects_corrupt_count_type() {
    let fixture = fixture_dir("provenance_count");
    provenance_fixture(&fixture, "generated/blr.rs", "\"not-an-integer\"");
    let result = catch_unwind(AssertUnwindSafe(|| provenance::load(&fixture)));
    let _ = fs::remove_dir_all(&fixture);
    assert!(
        result.is_err(),
        "provenance accepted a non-integer output count"
    );
}

#[test]
fn provenance_rejects_mismatched_generated_count() {
    let fixture = fixture_dir("provenance_count_value");
    provenance_fixture(&fixture, "generated/blr.rs", "1");
    fs::write(fixture.join("schema/rna_5_2.json"), br#"{"operators":{}}"#)
        .expect("write count fixture schema");
    let result = catch_unwind(AssertUnwindSafe(|| {
        let provenance = provenance::load(&fixture);
        provenance.assert_output_bound();
    }));
    let _ = fs::remove_dir_all(&fixture);
    assert!(
        result.is_err(),
        "provenance accepted a generated artifact whose recomputed count differs"
    );
}

#[test]
fn provenance_rejects_generated_operator_leakage() {
    let fixture = fixture_dir("provenance_operator");
    provenance_fixture(&fixture, "generated/blr.rs", "0");
    let output = b"pub mod bpy { pub fn data() {} pub fn context() {} pub mod types {} pub mod ops { pub fn leaked() {} } }\n";
    let output_path = fixture.join("generated/blr.rs");
    fs::write(&output_path, output).expect("write operator leakage fixture");
    let manifest_path = fixture.join("generated/provenance.json");
    let manifest = fs::read_to_string(&manifest_path).expect("read fixture manifest");
    let manifest = manifest
        .replace(
            "1e7498b3f3d6efa11a4ec9c1a134135122fad249349bee47558e03750f5abc99",
            &provenance::sha256_file(&output_path),
        )
        .replace("\"bytes\": 70", &format!("\"bytes\": {}", output.len()));
    fs::write(&manifest_path, manifest).expect("update leakage fixture identity");

    let result = catch_unwind(AssertUnwindSafe(|| {
        let provenance = provenance::load(&fixture);
        provenance.assert_output_bound();
    }));
    let _ = fs::remove_dir_all(&fixture);

    assert!(
        result.is_err(),
        "provenance accepted generated bpy.ops leakage"
    );
}

#[cfg(unix)]
#[test]
fn provenance_rejects_path_that_canonicalizes_outside_crate_root() {
    use std::os::unix::fs::symlink;

    let fixture = fixture_dir("provenance_path");
    provenance_fixture(&fixture, "generated/blr.rs", "0");
    let outside = fixture
        .parent()
        .expect("fixture has a parent")
        .join(format!("blr_sys_provenance_outside_{}", std::process::id()));
    fs::write(&outside, b"outside").expect("write outside fixture");
    fs::remove_file(fixture.join("schema/rna_5_2.json")).expect("remove fixture schema");
    symlink(&outside, fixture.join("schema/rna_5_2.json")).expect("link schema outside root");

    let result = catch_unwind(AssertUnwindSafe(|| provenance::load(&fixture)));
    let _ = fs::remove_dir_all(&fixture);
    let _ = fs::remove_file(&outside);
    assert!(
        result.is_err(),
        "provenance accepted a path whose canonical target is outside the crate root"
    );
}

#[cfg(unix)]
#[test]
fn provider_refuses_to_write_through_output_symlink() {
    use std::os::unix::fs::symlink;

    let fixture = fixture_dir("provider_output_symlink");
    let outside = fixture
        .parent()
        .expect("fixture has a parent")
        .join(format!(
            "blr_sys_provider_output_outside_{}",
            std::process::id()
        ));
    fs::write(&outside, b"sentinel").expect("write outside sentinel");
    let input = fixture.join("rna.json");
    let output = fixture.join("schema_ir.json");
    fs::write(&input, br#"{"types":{},"operators":{}}"#).expect("write minimal RNA input");
    symlink(&outside, &output).expect("link provider output outside the fixture");
    let provider = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/build_schema_ir.py");

    let result = Command::new(python_bin())
        .arg(provider)
        .arg("--allow-absent-used-types")
        .arg(&input)
        .arg(&output)
        .output()
        .expect("spawn provider with a symlinked output");
    let outside_contents = fs::read(&outside).expect("read outside sentinel");
    let _ = fs::remove_dir_all(&fixture);
    let _ = fs::remove_file(&outside);

    assert!(
        !result.status.success(),
        "provider followed an output symlink:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        outside_contents, b"sentinel",
        "provider modified the symlink target"
    );
}

#[cfg(unix)]
#[test]
fn provider_refuses_to_read_through_input_symlink() {
    use std::os::unix::fs::symlink;

    let fixture = fixture_dir("provider_input_symlink");
    let outside = fixture
        .parent()
        .expect("fixture has a parent")
        .join(format!(
            "blr_sys_provider_input_outside_{}",
            std::process::id()
        ));
    fs::write(&outside, br#"{"types":{},"operators":{}}"#).expect("write outside input");
    let input = fixture.join("rna.json");
    let output = fixture.join("schema_ir.json");
    symlink(&outside, &input).expect("link provider input outside the fixture");
    fs::write(&output, b"sentinel").expect("write output sentinel");
    let provider = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/build_schema_ir.py");

    let result = Command::new(python_bin())
        .arg(provider)
        .arg("--allow-absent-used-types")
        .arg(&input)
        .arg(&output)
        .output()
        .expect("spawn provider with a symlinked input");
    let output_contents = fs::read(&output).expect("read output sentinel");
    let _ = fs::remove_dir_all(&fixture);
    let _ = fs::remove_file(&outside);

    assert!(
        !result.status.success(),
        "provider followed an input symlink:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        output_contents, b"sentinel",
        "provider replaced output after unsafe input read"
    );
}

#[cfg(unix)]
#[test]
fn secure_temp_files_are_private_and_exclusive() {
    use std::os::unix::fs::PermissionsExt;

    let temp = provenance::SecureTempDir::new("contract");
    let file = temp.create_file("input.json");
    let directory_mode = fs::metadata(temp.directory())
        .expect("private temporary directory")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(directory_mode, 0o700);
    let file_mode = fs::metadata(temp.path("input.json"))
        .expect("reserved file")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file_mode, 0o600);
    let duplicate = catch_unwind(AssertUnwindSafe(|| temp.create_file("input.json")));
    assert!(
        duplicate.is_err(),
        "secure temp reservation allowed a duplicate path"
    );
    assert!(file.path().exists());
}

#[cfg(unix)]
#[test]
fn secure_temp_descriptor_rejects_path_replacement() {
    use std::os::unix::fs::symlink;

    let temp = provenance::SecureTempDir::new("descriptor");
    let file = temp.create_file("input.json");
    let outside = temp.directory().with_file_name(format!(
        "{}_replacement",
        temp.directory()
            .file_name()
            .expect("temporary directory has a name")
            .to_string_lossy()
    ));
    fs::write(&outside, b"replacement").expect("write replacement target");
    fs::remove_file(file.path()).expect("unlink reserved path");
    symlink(&outside, file.path()).expect("replace reserved path with a symlink");
    let result = catch_unwind(AssertUnwindSafe(|| file.assert_path_identity()));
    let _ = fs::remove_file(&outside);

    assert!(
        result.is_err(),
        "secure temp descriptor accepted a replaced path"
    );
}

#[cfg(unix)]
#[test]
fn atomic_output_preserves_destination_when_child_fails() {
    let fixture = fixture_dir("atomic_output_failure");
    let target = fixture.join("artifact.rs");
    fs::write(&target, b"old").expect("write original artifact");
    let output = provenance::AtomicOutput::new(&target);
    let staging = output.path().to_owned();

    let child = Command::new(python_bin())
        .arg("-c")
        .arg(
            r"import os, sys
with open(sys.argv[1], 'wb') as stream:
    stream.write(b'partial')
    stream.flush()
    os.fsync(stream.fileno())
os._exit(17)
",
        )
        .arg(&staging)
        .status()
        .expect("spawn interrupted atomic-output child");
    assert!(!child.success(), "failing child unexpectedly succeeded");
    drop(output);

    assert_eq!(fs::read(&target).expect("read preserved artifact"), b"old");
    assert!(
        !staging.exists(),
        "failed atomic publication left its staging path behind"
    );
    let _ = fs::remove_dir_all(&fixture);
}

#[cfg(unix)]
#[test]
fn atomic_output_flushes_and_replaces_in_the_same_directory() {
    let fixture = fixture_dir("atomic_output_success");
    let target = fixture.join("artifact.rs");
    fs::write(&target, b"old").expect("write original artifact");
    let mut output = provenance::AtomicOutput::new(&target);
    let staging = output.path().to_owned();
    assert_eq!(
        staging.parent(),
        target.parent(),
        "atomic staging escaped the destination directory"
    );
    let source = fixture.join("source.rs");
    fs::write(&source, b"new").expect("write completed source artifact");
    output
        .stage_from(&source)
        .expect("copy completed source artifact into staging");
    output.publish().expect("publish staged artifact");

    assert_eq!(fs::read(&target).expect("read published artifact"), b"new");
    assert!(
        !staging.exists(),
        "published atomic output retained its staging path"
    );
    let _ = fs::remove_dir_all(&fixture);
}

#[cfg(unix)]
#[test]
fn atomic_output_drop_cleans_staging_after_mode_preservation() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture_dir("atomic_output_mode_cleanup");
    let target = fixture.join("artifact.rs");
    fs::write(&target, b"old").expect("write original artifact");
    let output = provenance::AtomicOutput::new(&target);
    let staging = output.path().to_owned();
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o644))
        .expect("set staged mode to the destination mode");
    drop(output);

    assert!(
        !staging.exists(),
        "mode-preserved staging file was not cleaned after publication setup failed"
    );
    assert_eq!(fs::read(&target).expect("read preserved artifact"), b"old");
    let _ = fs::remove_dir_all(&fixture);
}

#[cfg(unix)]
#[test]
fn python_atomic_helpers_preserve_and_report_durable_outputs() {
    let fixture = fixture_dir("python_atomic_helpers");
    let provider = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/build_schema_ir.py");
    let dumper = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tools/dump_rna.py");
    let provider_output = fixture.join("provider.json");
    let dumper_output = fixture.join("dumper.json");

    // Load the exact helper definitions from each production script. This keeps the
    // fixture independent of Blender while still exercising the source implementation,
    // including its private capability checks and cleanup path.
    let script = r#"
import ast, json, os, pathlib, stat, sys, tempfile

def load_atomic(source_path):
    tree = ast.parse(pathlib.Path(source_path).read_text(encoding="utf-8"), source_path)
    names = {"_secure_open_flags", "_output_directory", "_open_sync_directory", "_sync_directory", "atomic_write_json"}
    body = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
    namespace = {"__builtins__": __builtins__, "json": json, "os": os, "stat": stat, "tempfile": tempfile}
    exec(compile(ast.Module(body=body, type_ignores=[]), source_path, "exec"), namespace)
    return namespace

def assert_no_staging(path):
    leaked = [item for item in path.parent.iterdir() if item.name.startswith("." + path.name + "-")]
    assert not leaked, "staging files survived: %r" % leaked

def check_helper(namespace, path):
    path.write_bytes(b"old")
    try:
        namespace["atomic_write_json"](path, {"partial": ["prefix", object()]})
    except TypeError:
        pass
    else:
        raise AssertionError("partial serialization unexpectedly succeeded")
    assert path.read_bytes() == b"old", "serialization failure replaced the destination"
    assert_no_staging(path)

    path.write_bytes(b"old")
    real_fsync = namespace["os"].fsync
    calls = [0]
    def fail_file_sync(fd):
        calls[0] += 1
        if calls[0] == 1:
            raise OSError("injected file fsync failure")
        return real_fsync(fd)
    namespace["os"].fsync = fail_file_sync
    try:
        try:
            namespace["atomic_write_json"](path, {"blocked": [1]})
        except OSError as error:
            assert "injected file fsync failure" in str(error)
        else:
            raise AssertionError("file fsync failure was swallowed")
    finally:
        namespace["os"].fsync = real_fsync
    assert path.read_bytes() == b"old", "file fsync failure replaced the destination"
    assert_no_staging(path)

    path.write_bytes(b"old")
    real_fsync = namespace["os"].fsync
    calls = [0]
    def fail_directory_sync(fd):
        calls[0] += 1
        if calls[0] == 2:
            raise OSError("injected directory fsync failure")
        return real_fsync(fd)
    namespace["os"].fsync = fail_directory_sync
    try:
        try:
            namespace["atomic_write_json"](path, {"new": [1]})
        except OSError as error:
            assert "injected directory fsync failure" in str(error)
        else:
            raise AssertionError("directory fsync failure was swallowed")
    finally:
        namespace["os"].fsync = real_fsync
    assert json.loads(path.read_text(encoding="utf-8")) == {"new": [1]}, "post-rename bytes lost"
    assert_no_staging(path)

    for capability in ("O_NOFOLLOW", "O_DIRECTORY"):
        path.write_bytes(b"old")
        original = getattr(namespace["os"], capability)
        setattr(namespace["os"], capability, 0)
        try:
            try:
                namespace["atomic_write_json"](path, {"blocked": True})
            except RuntimeError as error:
                assert "unsupported" in str(error)
            else:
                raise AssertionError("missing %s capability was accepted" % capability)
        finally:
            setattr(namespace["os"], capability, original)
        assert path.read_bytes() == b"old", "capability failure replaced the destination"
        assert_no_staging(path)

check_helper(load_atomic(sys.argv[1]), pathlib.Path(sys.argv[3]))
check_helper(load_atomic(sys.argv[2]), pathlib.Path(sys.argv[4]))
"#;
    let result = Command::new(python_bin())
        .arg("-c")
        .arg(script)
        .arg(&provider)
        .arg(&dumper)
        .arg(&provider_output)
        .arg(&dumper_output)
        .output()
        .expect("spawn source-loaded Python atomic durability fixture");
    let _ = fs::remove_dir_all(&fixture);
    assert!(
        result.status.success(),
        "Python atomic durability fixture failed:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn generator_rejects_nested_manifest_path() {
    const CHILD: &str = "BLR_TEST_NESTED_MANIFEST_CHILD";

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let provenance = provenance::Provenance {
        root: root.clone(),
        blender: "5.2.0".to_owned(),
        schema_path: root.join("schema/rna_5_2.json"),
        schema_sha256: "0".repeat(64),
        provider_path: root.join("tools/build_schema_ir.py"),
        provider_sha256: "0".repeat(64),
        generator_repository: "https://github.com/AndrejOrsula/pyo3_bindgen".to_owned(),
        generator_revision: "0".repeat(40),
        pyo3_version: "0.29.3".to_owned(),
        emit_flags: Vec::new(),
        ir_schema_version: 1,
        output_path: root.join("generated/blr.rs"),
        output_sha256: "0".repeat(64),
        output_bytes: 0,
        output_counts: provenance::OutputCounts {
            classes: 0,
            enums: 0,
            module_anchors: 0,
            operators_dropped: 0,
        },
    };
    // Configure the environment before spawning; Rust's test harness is multithreaded.
    if env::var_os(CHILD).is_none() {
        let status = Command::new(env::current_exe().expect("test executable"))
            .args([
                "--exact",
                "generator_rejects_nested_manifest_path",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env_remove("PYO3_BINDGEN_BIN")
            .env("PYO3_BINDGEN_MANIFEST_DIR", root.join("Cargo.toml"))
            .status()
            .expect("spawn nested-manifest test");
        assert!(status.success(), "nested-manifest child failed: {status}");
        return;
    }
    let result = catch_unwind(AssertUnwindSafe(|| provenance.generator_command()));
    assert!(
        result.is_err(),
        "generator accepted a nested blr_sys Cargo.toml as its manifest"
    );
}

#[test]
fn committed_provenance_binds_schema_and_generated_counts() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let provenance = provenance::load(&root);
    provenance.assert_output_bound();
}
