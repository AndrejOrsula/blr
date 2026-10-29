#!/usr/bin/env python3
"""Verify the common Emscripten and CPython inputs against headless exact pins."""

import argparse
import hashlib
import json
import os
import runpy
import shlex
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PINS = json.loads((ROOT / "pins.json").read_text(encoding="utf-8"))
HELPERS = runpy.run_path(str(ROOT / "verify-dependencies.py"))


def fail(message):
    raise SystemExit(message)


def sha(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def verify_rustc_identity(rustc: Path, pinned_version: str, pinned_commit: str) -> None:
    actual_version = subprocess.check_output(
        [str(rustc), "--version"], text=True
    ).strip()
    if actual_version != f"rustc {pinned_version}":
        fail(f"Rust compiler version differs from exact pins: {actual_version!r}")
    verbose = subprocess.check_output([str(rustc), "--version", "--verbose"], text=True)
    metadata = {}
    for line in verbose.splitlines():
        key, separator, value = line.partition(":")
        if separator:
            metadata[key.strip()] = value.strip()
    if metadata.get("commit-hash") != pinned_commit:
        fail("Rust compiler commit differs from exact pins")


def emcc_version(emcc: Path, emsdk: Path, em_cache: Path) -> str:
    """Return emcc's version using the explicitly selected SDK configuration/cache."""
    environment = os.environ.copy()
    environment.update(
        {
            "EM_CACHE": str(em_cache),
            "EM_CONFIG": str(emsdk / ".emscripten"),
        }
    )
    return subprocess.check_output(
        [str(emcc), "--version"], text=True, env=environment
    ).splitlines()[0]


def validate_profile_arguments(profile_args, dependencies_root):
    if not any(profile_args) and dependencies_root is None:
        return None
    if not all(profile_args) or dependencies_root is None:
        fail(
            "GUI profile verification requires preset, cache, build directory, link command, and dependencies root"
        )
    if not dependencies_root.is_absolute() or not dependencies_root.is_dir():
        fail("GUI profile dependencies root must be an absolute existing directory")
    return dependencies_root.resolve(strict=True)


def verify_profile_compiler_flags(cache, dependencies_root: Path) -> None:
    escaped_root = str(dependencies_root).replace("\\", "\\\\").replace('"', '\\"')
    selected_flag = f'-ffile-prefix-map="{escaped_root}"=/blr-shader-dependencies'
    expected = [
        "-pthread",
        "-fexceptions",
        "-msimd128",
        "-msse4.2",
        "--use-port=emdawnwebgpu",
        f"-ffile-prefix-map={dependencies_root}=/blr-shader-dependencies",
    ]
    for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS"):
        if shlex.split(cache.get(key, "")) != expected:
            fail(f"GUI CMake cache differs from exact profile: {key}")
    if cache.get("BLR_SHADER_PATH_REMAP_FLAG") != selected_flag:
        fail("GUI CMake cache differs from the exact shader build-info remap")


def verify_node_executables(cache, emsdk: Path) -> None:
    node_version = PINS["emscripten"]["node_version"]
    node_dir = Path("node") / f"{node_version.removeprefix('v')}_64bit"
    expected_node = str((emsdk / node_dir / "bin/node").resolve(strict=True))
    for key in ("CMAKE_CROSSCOMPILING_EMULATOR", "NODE_JS_EXECUTABLE"):
        if cache.get(key) != expected_node:
            fail(f"GUI CMake cache does not select pinned Node: {key}")


def verify_gui_profile(
    preset: Path,
    cache_path: Path,
    build_dir: Path,
    link_command: Path,
    emsdk: Path,
    sysroot: Path,
    python_native: Path,
    dependencies_root: Path,
) -> None:
    helper = runpy.run_path(str(ROOT / "verify-blender-preset-cache.py"))
    if helper["verify"](preset, cache_path, build_dir) != 0:
        fail("GUI preset-owned CMake cache values differ from the maintained preset")
    cache = {}
    for line in cache_path.read_text(encoding="utf-8").splitlines():
        if line and not line.startswith("#") and ":" in line and "=" in line:
            key, value = line.split(":", 1)[0], line.split("=", 1)[1]
            cache[key] = value
    expected = {
        "CMAKE_BUILD_TYPE": "Release",
        "CMAKE_C_FLAGS_RELEASE": "-O2 -DNDEBUG",
        "CMAKE_CXX_FLAGS_RELEASE": "-O2 -DNDEBUG",
        "CMAKE_EXE_LINKER_FLAGS": "-pthread -fexceptions -msimd128 -msse4.2 --use-port=emdawnwebgpu -sERROR_ON_UNDEFINED_SYMBOLS=1 -sEXIT_RUNTIME=0 -sDEFAULT_TO_CXX -sINCOMING_MODULE_JS_API=arguments,canvas,locateFile,onAbort,onExit,onRuntimeInitialized,preRun,printErr,wasmBinary",
        "CMAKE_EXE_LINKER_FLAGS_RELEASE": "",
        "CMAKE_GENERATOR": "Unix Makefiles",
        "PYTHON_VERSION": "3.13",
    }
    for key, value in expected.items():
        if cache.get(key) != value:
            fail(f"GUI CMake cache differs from exact profile: {key}")
    verify_profile_compiler_flags(cache, dependencies_root)
    verify_node_executables(cache, emsdk)
    make_pin = PINS["host_tools"]["make"]["path"]
    if Path(cache.get("CMAKE_MAKE_PROGRAM", "")).resolve() != Path(make_pin).resolve():
        fail("GUI CMake cache does not select pinned make")
    path_expectations = {
        "CMAKE_PREFIX_PATH": sysroot,
        "CMAKE_FIND_ROOT_PATH": sysroot,
        "PYTHON_EXECUTABLE": python_native,
        "PYTHON_INCLUDE_DIR": sysroot / "include/python3.13",
        "PYTHON_INCLUDE_CONFIG_DIR": sysroot / "include/python3.13",
        "PYTHON_LIBRARY": sysroot / "lib/libpython3.13.a",
        "PYTHON_LIBPATH": sysroot / "lib",
        "PYTHON_SITE_PACKAGES": sysroot / "lib/python3.13/site-packages",
        "CMAKE_TOOLCHAIN_FILE": emsdk
        / "upstream/emscripten/cmake/Modules/Platform/Emscripten.cmake",
    }
    for key, value in path_expectations.items():
        if not cache.get(key) or Path(cache[key]).resolve() != Path(value).resolve():
            fail(f"GUI CMake cache path differs from selected input: {key}")
    tokens = shlex.split(link_command.read_text(encoding="utf-8"))
    if not tokens:
        fail("GUI creator link command is empty")
    options = {}
    for token in tokens:
        if token.startswith("-s") and "=" in token:
            key, value = token[2:].split("=", 1)
            options.setdefault(key, set()).add(value)
    runtime_options = {
        "ERROR_ON_UNDEFINED_SYMBOLS": "1",
        "EXIT_RUNTIME": "0",
        "PROXY_TO_PTHREAD": "1",
        "PTHREAD_POOL_SIZE": "8",
        "PTHREAD_POOL_SIZE_STRICT": "0",
        "STACK_SIZE": "16777216",
        "DEFAULT_PTHREAD_STACK_SIZE": "4194304",
        "OFFSCREENCANVAS_SUPPORT": "1",
        "OFFSCREENCANVASES_TO_PTHREAD": "#canvas",
        "FORCE_FILESYSTEM": "1",
        "EXPORTED_RUNTIME_METHODS": "FS,ccall,cwrap,ENV",
        "ENVIRONMENT": "web,worker",
    }
    for key, value in runtime_options.items():
        if options.get(key) != {value}:
            fail(f"GUI creator link command has missing or conflicting -s{key} value")
    if "WARN_ON_UNDEFINED_SYMBOLS" in options or "WASMFS" in " ".join(tokens):
        fail(
            "GUI creator link command enables warnings-only undefined checks or WASMFS"
        )
    for flag in ("-pthread", "-fexceptions", "--use-port=emdawnwebgpu"):
        if flag not in tokens:
            fail(f"GUI creator link command lacks {flag}")


def verify_bridge_receipt(
    archive: Path, receipt_path: Path, rust_root: Path, emsdk: Path
) -> None:
    receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
    if receipt.get("schema") != "blr-bridge-staticlib-v1":
        fail("bridge static library receipt schema mismatch")
    archive_record = receipt.get("archive", {})
    if archive_record.get("size") != archive.stat().st_size or archive_record.get(
        "sha256"
    ) != sha(archive):
        fail("bridge static library receipt does not match archive")
    rust = PINS["rust"]
    em = PINS["emscripten"]
    library_lock = rust_root / "lib/rustlib/src/rust/library/Cargo.lock"
    expected_inputs = {
        "build_script_sha256": sha(ROOT / "build-bridge-staticlib.sh"),
        "bridge_cargo_toml_sha256": sha(ROOT.parent / "bridge/Cargo.toml"),
        "bridge_cargo_lock_sha256": sha(ROOT.parent / "bridge/Cargo.lock"),
        "bridge_lib_rs_sha256": sha(ROOT.parent / "bridge/src/lib.rs"),
        "rust_library_cargo_lock_sha256": sha(library_lock),
        "workspace_production_sources_sha256": HELPERS[
            "production_source_closure_sha256"
        ](),
    }
    if receipt.get("inputs") != expected_inputs:
        fail(
            "bridge static library receipt source/tool inputs differ from current production closure"
        )
    expected_toolchain = {
        "rustc_commit": rust["rustc_commit"],
        "emsdk_source_commit": em["emsdk_source_commit"],
        "resolved_sdk_commit": em["resolved_sdk_commit"],
        "llvm_commit": em["llvm_commit"],
        "rust_lib_tree_sha256": rust["rust_lib_tree_sha256"],
        "rustlib_tree_sha256": rust["rustlib_tree_sha256"],
        "emsdk_upstream_tree_sha256": em["distribution_tree_sha256"]["upstream"],
        "emsdk_node_tree_sha256": em["distribution_tree_sha256"]["node"],
    }
    # The build records the SDK path and the tree hashes it observed. The trees must
    # equal the pins, which the GUI entrypoint also checks against the selected trees, and the
    # path must name the selected SDK.
    toolchain = receipt.get("toolchain")
    if not isinstance(toolchain, dict) or set(toolchain) != {
        *expected_toolchain,
        "emsdk_path",
    }:
        fail("bridge receipt toolchain identity differs from maintained pins")
    if any(toolchain[key] != value for key, value in expected_toolchain.items()):
        fail("bridge receipt toolchain identity differs from maintained pins")
    if toolchain["emsdk_path"] != str(emsdk.resolve(strict=True)):
        fail("bridge staticlib receipt emsdk path mismatch")
    if (
        not (rust_root / "bin/rustc").is_file()
        or not (emsdk / "emsdk_env.sh").is_file()
    ):
        fail("selected Rust or Emscripten toolchain is incomplete")


def verify_attestation(
    attestation_path: Path,
    archive: Path,
    bridge_receipt: Path,
    rust_root: Path,
    emsdk: Path,
    gui_em_cache: Path,
) -> None:
    attestation = json.loads(attestation_path.read_text(encoding="utf-8"))
    rust = PINS["rust"]
    em = PINS["emscripten"]
    archive_record = attestation.get("archive", {})
    if (
        attestation.get("schema") != "blr-gui-bridge-wasm-build-attestation-v1"
        or archive_record.get("size") != archive.stat().st_size
        or archive_record.get("sha256") != sha(archive)
        or Path(archive_record.get("path", "")).resolve() != archive.resolve()
    ):
        fail("GUI bridge attestation does not match selected archive")
    if attestation.get("rust_commit") != rust["rustc_commit"] or attestation.get(
        "maintained_recipe_sha256"
    ) != sha(ROOT / "build-bridge-staticlib.sh"):
        fail("GUI bridge attestation Rust or recipe identity mismatch")
    sdk = attestation.get("emsdk", {})
    expected_sdk = {
        "source_commit": em["emsdk_source_commit"],
        "resolved_sdk_commit": em["resolved_sdk_commit"],
        "llvm_commit": em["llvm_commit"],
        "activation_config_sha256": em["activation_config_sha256"],
        "upstream_tree_sha256": em["distribution_tree_sha256"]["upstream"],
        "node_tree_sha256": em["distribution_tree_sha256"]["node"],
    }
    if (
        any(sdk.get(key) != value for key, value in expected_sdk.items())
        or Path(sdk.get("path", "")).resolve() != emsdk.resolve()
    ):
        fail("GUI bridge attestation does not bind exact selected Emscripten SDK")
    recipe_receipt = attestation.get("recipe_receipt", {})
    receipt_path = Path(recipe_receipt.get("path", ""))
    if (
        not receipt_path.is_absolute()
        or receipt_path.resolve() != bridge_receipt.resolve()
        or recipe_receipt.get("sha256") != sha(bridge_receipt)
    ):
        fail("GUI bridge attestation does not bind current standard bridge receipt")
    adapter = attestation.get("environment_adapter", {})
    adapter_path = Path(adapter.get("path", ""))
    if (
        not adapter_path.is_absolute()
        or not adapter_path.is_file()
        or adapter.get("sha256") != sha(adapter_path)
    ):
        fail("GUI bridge attestation environment adapter bytes changed")
    adapter_text = adapter_path.read_text(encoding="utf-8")
    bridge_cache = Path(attestation.get("private_emscripten_cache", ""))
    if not bridge_cache.is_absolute() or not bridge_cache.is_dir():
        fail("GUI bridge attestation does not name its private Emscripten cache")
    bridge_cache = bridge_cache.resolve(strict=True)
    gui_em_cache = gui_em_cache.resolve(strict=True)
    if (
        bridge_cache == gui_em_cache
        or bridge_cache in gui_em_cache.parents
        or gui_em_cache in bridge_cache.parents
    ):
        fail("GUI build and bridge Emscripten caches must be separate private trees")
    sdk_cache = (emsdk / "upstream/emscripten/cache").resolve(strict=True)
    if (
        bridge_cache == sdk_cache
        or bridge_cache in sdk_cache.parents
        or sdk_cache in bridge_cache.parents
    ):
        fail("bridge Emscripten cache overlaps the pinned SDK cache")
    adapter_lines = adapter_text.splitlines()
    sdk_source = next(
        (
            index
            for index, line in enumerate(adapter_lines)
            if str(emsdk / "emsdk_env.sh") in line and "source" in line
        ),
        None,
    )
    cache_export = next(
        (
            index
            for index, line in enumerate(adapter_lines)
            if str(bridge_cache) in line and "EM_CACHE" in line and "export" in line
        ),
        None,
    )
    if sdk_source is None or cache_export is None or cache_export <= sdk_source:
        fail("GUI bridge adapter does not bind the SDK and private Emscripten cache")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--emsdk", type=Path, required=True)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--python-native", type=Path, required=True)
    parser.add_argument("--python-native-receipt", type=Path, required=True)
    parser.add_argument("--rust-root", type=Path, required=True)
    parser.add_argument("--em-cache", type=Path, required=True)
    parser.add_argument("--bridge-archive", type=Path)
    parser.add_argument("--bridge-receipt", type=Path)
    parser.add_argument("--bridge-attestation", type=Path)
    parser.add_argument("--profile-preset", type=Path)
    parser.add_argument("--profile-cache", type=Path)
    parser.add_argument("--profile-build-dir", type=Path)
    parser.add_argument("--profile-link-command", type=Path)
    parser.add_argument("--profile-dependencies-root", type=Path)
    args = parser.parse_args()
    if any(
        not path.is_absolute()
        for path in (
            args.emsdk,
            args.sysroot,
            args.python_native,
            args.python_native_receipt,
            args.rust_root,
            args.em_cache,
        )
    ):
        fail("toolchain input paths must be absolute")
    profile_args = (
        args.profile_preset,
        args.profile_cache,
        args.profile_build_dir,
        args.profile_link_command,
    )
    profile_dependencies_root = validate_profile_arguments(
        profile_args, args.profile_dependencies_root
    )
    emsdk, sysroot, native, rust_root, gui_em_cache = (
        path.resolve(strict=True)
        for path in (
            args.emsdk,
            args.sysroot,
            args.python_native,
            args.rust_root,
            args.em_cache,
        )
    )
    em = PINS["emscripten"]
    node_dir = Path("node") / f"{em['node_version'].removeprefix('v')}_64bit"
    if (
        subprocess.check_output(
            ["git", "-C", str(emsdk), "rev-parse", "HEAD"], text=True
        ).strip()
        != em["emsdk_source_commit"]
    ):
        fail("Emscripten source revision differs from exact pins")
    if sha(emsdk / "upstream/emscripten/emcc.py") != em["tool_sha256"]["emcc_py"]:
        fail("Emscripten compiler bytes differ from exact pins")
    if (
        sha(emsdk / "upstream/bin/clang") != em["tool_sha256"]["clang"]
        or sha(emsdk / "upstream/bin/wasm-ld") != em["tool_sha256"]["wasm_ld"]
    ):
        fail("Emscripten LLVM/LLD bytes differ from exact pins")
    if sha(emsdk / node_dir / "bin/node") != em["tool_sha256"]["node"]:
        fail("Emscripten Node bytes differ from exact pins")
    if sha(emsdk / ".emscripten") != em["activation_config_sha256"]:
        fail("Emscripten activation configuration differs from exact pins")
    if (
        emsdk / "upstream/.emsdk_version"
    ).read_text().strip() != f"releases-{em['resolved_sdk_commit']}-64bit":
        fail("resolved Emscripten SDK release differs from exact pins")
    if (
        subprocess.check_output(
            [str(emsdk / node_dir / "bin/node"), "--version"], text=True
        ).strip()
        != em["node_version"]
    ):
        fail("Emscripten Node version differs from exact pins")
    emcc = emcc_version(emsdk / "upstream/emscripten/emcc", emsdk, gui_em_cache)
    if em["emcc_version"] not in emcc:
        fail("Emscripten compiler version differs from exact pins")
    for tool in ("clang", "wasm-ld"):
        version = subprocess.check_output(
            [str(emsdk / f"upstream/bin/{tool}"), "--version"], text=True
        ).splitlines()[0]
        if em["llvm_commit"] not in version:
            fail(f"Emscripten {tool} commit differs from exact pins")
    for name, actual in (
        ("upstream", HELPERS["emsdk_upstream_tree_sha256"](emsdk / "upstream")),
        ("node", HELPERS["tree_sha256"](emsdk / str(node_dir), distribution=True)),
    ):
        if actual != em["distribution_tree_sha256"][name]:
            fail(f"Emscripten {name} tree differs from exact pins")
    rust = PINS["rust"]
    verify_rustc_identity(
        rust_root / "bin/rustc", rust["rustc_version"], rust["rustc_commit"]
    )
    if (
        sha(rust_root / "bin/rustc") != rust["tool_sha256"]["rustc"]
        or sha(rust_root / "bin/cargo") != rust["tool_sha256"]["cargo"]
    ):
        fail("Rust compiler or Cargo bytes differ from exact pins")
    if HELPERS["rust_toolchain_tree_sha256"](rust_root) != (
        rust["rust_lib_tree_sha256"],
        rust["rustlib_tree_sha256"],
    ):
        fail("Rust library or rustlib tree differs from exact pins")
    if (
        subprocess.check_output(
            [str(rust_root / "bin/cargo"), "--version"], text=True
        ).strip()
        != f"cargo {rust['cargo_version']}"
    ):
        fail("Cargo version differs from exact pins")
    cpython = PINS["cpython"]
    if (
        subprocess.check_output([str(native), "--version"], text=True).strip()
        != f"Python {cpython['version']}"
    ):
        fail("native CPython version differs from exact pins")
    if (
        HELPERS["tree_sha256"](sysroot, logical_root=HELPERS["SYSROOT_LOGICAL_ROOT"])
        != cpython["sysroot_tree_sha256"]
    ):
        fail("wasm sysroot tree differs from exact pins")
    for name, expected in cpython["verified_wasm_inputs"].items():
        path = sysroot / (
            "include/python3.13/pyconfig.h" if name == "pyconfig.h" else f"lib/{name}"
        )
        if sha(path) != expected:
            fail(f"wasm CPython input differs from exact pin: {name}")
    receipt = json.loads(args.python_native_receipt.read_text(encoding="utf-8"))
    if (
        receipt.get("schema") != "blr-native-python-v1"
        or receipt.get("python_version") != cpython["version"]
    ):
        fail("native CPython build receipt differs from exact pins")
    record = receipt.get("python", {})
    if record.get("size") != native.stat().st_size or record.get("sha256") != sha(
        native
    ):
        fail("native CPython receipt does not match selected executable")
    bridge_args = (args.bridge_archive, args.bridge_receipt, args.bridge_attestation)
    if any(bridge_args) and not all(bridge_args):
        fail("bridge verification requires archive, receipt, and attestation together")
    if all(bridge_args):
        verify_bridge_receipt(
            args.bridge_archive.resolve(strict=True),
            args.bridge_receipt.resolve(strict=True),
            rust_root,
            emsdk,
        )
        verify_attestation(
            args.bridge_attestation.resolve(strict=True),
            args.bridge_archive.resolve(strict=True),
            args.bridge_receipt.resolve(strict=True),
            rust_root,
            emsdk,
            gui_em_cache,
        )
    if all(profile_args):
        verify_gui_profile(
            args.profile_preset,
            args.profile_cache,
            args.profile_build_dir,
            args.profile_link_command,
            emsdk,
            sysroot,
            native,
            profile_dependencies_root,
        )
    print(
        f"GUI_TOOLCHAIN_INPUTS_OK emsdk={PINS['emscripten']['emsdk_tag']} "
        f"cpython={cpython['version']} sysroot=exact"
    )


if __name__ == "__main__":
    main()
