#!/usr/bin/env python3
"""Check GUI toolchain verification binds emcc to its selected SDK/cache."""

import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path

VERIFY = runpy.run_path(str(Path(__file__).with_name("verify-toolchain.py")))
PINS = json.loads((Path(__file__).parents[1] / "pins.json").read_text(encoding="utf-8"))


def check_direct_activation_sites(root: Path) -> None:
    gui = Path(__file__).resolve().parent
    scripts = (
        gui / "configure-gui.sh",
        gui / "build-gui.sh",
        gui / "dependencies/build.sh",
    )
    sdk = root / "direct-sdk"
    sdk.mkdir()
    (sdk / ".emscripten").touch()
    (sdk / "emsdk_env.sh").write_text(
        'export EM_CONFIG="$BLR_WRONG_CONFIG"\n' 'export EM_CACHE="$BLR_WRONG_CACHE"\n',
        encoding="utf-8",
    )
    bin_dir = root / "direct-bin"
    bin_dir.mkdir()
    em_config = bin_dir / "em-config"
    em_config.write_text(
        "#!/usr/bin/env bash\n"
        '[[ "${1:-}" = EM_CONFIG ]] || exit 2\n'
        'printf "%s\\n" "$EM_CONFIG"\n',
        encoding="utf-8",
    )
    em_config.chmod(0o755)
    for script in scripts:
        lines = script.read_text(encoding="utf-8").splitlines()
        start = next(
            index
            for index, line in enumerate(lines)
            if line.strip() == 'source "$emsdk/emsdk_env.sh" >/dev/null'
            or line.strip() == 'source "$EMSDK/emsdk_env.sh" >/dev/null'
        )
        activation = [lines[start]]
        for line in lines[start + 1 :]:
            stripped = line.strip()
            if stripped.startswith("export EM_CACHE=") or stripped.startswith(
                "export EM_CONFIG="
            ):
                activation.append(line)
            else:
                break
        result = subprocess.run(
            ["bash", "-c", "\n".join(activation) + "\nem-config EM_CONFIG"],
            env={
                **os.environ,
                "EMSDK": str(sdk),
                "emsdk": str(sdk),
                "BLR_WRONG_CONFIG": str(root / "ambient-config"),
                "BLR_WRONG_CACHE": str(root / "ambient-cache"),
                "EM_CONFIG": str(root / "inherited-config"),
                "PATH": f"{bin_dir}:{os.environ.get('PATH', '')}",
            },
            text=True,
            capture_output=True,
            check=True,
        )
        if result.stdout.strip() != str(sdk / ".emscripten"):
            raise AssertionError(
                f"{script.name} selected wrong EM_CONFIG: {result.stdout!r}"
            )


def check_node_cache_contract(root: Path) -> None:
    gui = Path(__file__).resolve().parent
    configure = (gui / "configure-gui.sh").read_text(encoding="utf-8")
    build = (gui / "build-gui.sh").read_text(encoding="utf-8")
    if '-DCMAKE_CROSSCOMPILING_EMULATOR:FILEPATH="$node"' not in configure or (
        '-DNODE_JS_EXECUTABLE:FILEPATH="$node"' not in configure
    ):
        raise AssertionError("GUI configure does not replace cached Node executables")
    if 'PATH="$(dirname -- "$node"):$PATH" cmake --build' not in build:
        raise AssertionError(
            "GUI build does not pin Node for generated shebang recipes"
        )
    if "verify_node_executables(cache, emsdk)" not in (
        gui / "verify-toolchain.py"
    ).read_text(encoding="utf-8"):
        raise AssertionError("GUI build does not validate both cached Node executables")
    node_version = PINS["emscripten"]["node_version"]
    sdk = root / "node sdk"
    sdk.mkdir()
    node = sdk / "node" / f"{node_version[1:]}_64bit/bin/node"
    node.parent.mkdir(parents=True)
    node.write_text("#!/bin/sh\nprintf '%s\\n' pinned-node\n", encoding="utf-8")
    node.chmod(0o755)
    expected = node.resolve()
    cache = {
        "CMAKE_CROSSCOMPILING_EMULATOR": str(expected),
        "NODE_JS_EXECUTABLE": str(expected),
    }
    VERIFY["verify_node_executables"](cache, sdk)
    for key in cache:
        stale = dict(cache)
        stale[key] = "/usr/bin/nodejs"
        try:
            VERIFY["verify_node_executables"](stale, sdk)
        except SystemExit:
            continue
        raise AssertionError(f"GUI cache accepted stale {key}")
    shebang_recipe = sdk / "datatoc.js"
    shebang_recipe.write_text(
        "#!/usr/bin/env node\nprocess.stdout.write('datatoc-pinned\\n');\n",
        encoding="utf-8",
    )
    shebang_recipe.chmod(0o755)
    cmake_bin = root / "cmake-bin"
    cmake_bin.mkdir()
    fake_cmake = cmake_bin / "cmake"
    fake_cmake.write_text(
        '#!/bin/sh\nexec "$BLR_FIXTURE_SHEBANG_RECIPE"\n', encoding="utf-8"
    )
    fake_cmake.chmod(0o755)
    result = subprocess.run(
        [
            "bash",
            "-c",
            'PATH="$(dirname -- "$node"):$PATH" cmake --build "$build_dir" --target blender --parallel "$jobs"',
        ],
        env={
            **os.environ,
            "PATH": f"{cmake_bin}:{os.environ.get('PATH', '')}",
            "BLR_FIXTURE_SHEBANG_RECIPE": str(shebang_recipe),
            "node": str(node),
            "build_dir": str(root / "build"),
            "jobs": "1",
        },
        text=True,
        capture_output=True,
        check=True,
    )
    if result.stdout.strip() != "pinned-node":
        raise AssertionError("generated shebang did not resolve the pinned PATH Node")


def check_bridge_receipt_identity(root: Path) -> None:
    """The receipt's pinned toolchain subset and its observed SDK identity are both checked."""
    rust_root = root / "bridge-rust"
    (rust_root / "bin").mkdir(parents=True)
    (rust_root / "bin/rustc").write_text("rustc\n", encoding="utf-8")
    library_lock = rust_root / "lib/rustlib/src/rust/library/Cargo.lock"
    library_lock.parent.mkdir(parents=True)
    library_lock.write_text("# library lock\n", encoding="utf-8")
    emsdk = root / "bridge-sdk"
    emsdk.mkdir()
    (emsdk / "emsdk_env.sh").write_text("# env\n", encoding="utf-8")
    archive = root / "libblr_browser_scene_bridge.a"
    archive.write_bytes(b"!<arch>\n")
    runtime = Path(__file__).resolve().parents[1]
    rust, em = PINS["rust"], PINS["emscripten"]
    observed = {
        "emsdk_path": str(emsdk.resolve()),
        "emsdk_upstream_tree_sha256": em["distribution_tree_sha256"]["upstream"],
        "emsdk_node_tree_sha256": em["distribution_tree_sha256"]["node"],
    }
    receipt = {
        "schema": "blr-bridge-staticlib-v1",
        "archive": {"size": archive.stat().st_size, "sha256": VERIFY["sha"](archive)},
        "inputs": {
            "build_script_sha256": VERIFY["sha"](runtime / "build-bridge-staticlib.sh"),
            "bridge_cargo_toml_sha256": VERIFY["sha"](
                runtime.parent / "bridge/Cargo.toml"
            ),
            "bridge_cargo_lock_sha256": VERIFY["sha"](
                runtime.parent / "bridge/Cargo.lock"
            ),
            "bridge_lib_rs_sha256": VERIFY["sha"](runtime.parent / "bridge/src/lib.rs"),
            "rust_library_cargo_lock_sha256": VERIFY["sha"](library_lock),
            "workspace_production_sources_sha256": VERIFY["HELPERS"][
                "production_source_closure_sha256"
            ](),
        },
        "toolchain": {
            **observed,
            "rust_lib_tree_sha256": rust["rust_lib_tree_sha256"],
            "rustlib_tree_sha256": rust["rustlib_tree_sha256"],
            "rustc_commit": rust["rustc_commit"],
            "emsdk_source_commit": em["emsdk_source_commit"],
            "resolved_sdk_commit": em["resolved_sdk_commit"],
            "llvm_commit": em["llvm_commit"],
        },
    }
    receipt_path = root / "bridge-staticlib-receipt.json"
    receipt_path.write_text(json.dumps(receipt), encoding="utf-8")
    VERIFY["verify_bridge_receipt"](archive, receipt_path, rust_root, emsdk)
    changes = [
        ("rustc_commit", "f" * 40),
        ("llvm_commit", "e" * 40),
        ("emsdk_upstream_tree_sha256", "0" * 64),
        ("emsdk_path", str(root / "other-sdk")),
        ("unexpected", "value"),
    ]
    for key, value in changes:
        changed = json.loads(json.dumps(receipt))
        changed["toolchain"][key] = value
        receipt_path.write_text(json.dumps(changed), encoding="utf-8")
        try:
            VERIFY["verify_bridge_receipt"](archive, receipt_path, rust_root, emsdk)
        except SystemExit:
            continue
        raise AssertionError(f"bridge receipt with a changed {key} was accepted")


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-toolchain-cache-") as temporary:
        root = Path(temporary)
        check_direct_activation_sites(root)
        check_node_cache_contract(root)
        check_bridge_receipt_identity(root)
        sdk = root / "selected-sdk"
        sdk.mkdir()
        selected_cache = root / "selected-cache"
        selected_cache.mkdir()
        observed = root / "child-environment.json"
        fake_emcc = root / "emcc"
        fake_emcc.write_text(
            "#!/usr/bin/env python3\n"
            "import json, os, pathlib, sys\n"
            f"pathlib.Path({str(observed)!r}).write_text(json.dumps({{'EM_CACHE': os.environ.get('EM_CACHE'), 'EM_CONFIG': os.environ.get('EM_CONFIG')}}))\n"
            "print('emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) 6.0.13 (fixture)')\n",
            encoding="utf-8",
        )
        fake_emcc.chmod(0o755)
        original_cache = os.environ.get("EM_CACHE")
        original_config = os.environ.get("EM_CONFIG")
        try:
            for ambient in (None, str(root / "wrong-cache")):
                if ambient is None:
                    os.environ.pop("EM_CACHE", None)
                    os.environ.pop("EM_CONFIG", None)
                else:
                    os.environ["EM_CACHE"] = ambient
                    os.environ["EM_CONFIG"] = str(root / "wrong-sdk-config")
                observed.unlink(missing_ok=True)
                actual = VERIFY["emcc_version"](fake_emcc, sdk, selected_cache)
                environment = json.loads(observed.read_text(encoding="utf-8"))
                assert "6.0.13" in actual, actual
                assert environment == {
                    "EM_CACHE": str(selected_cache),
                    "EM_CONFIG": str(sdk / ".emscripten"),
                }, environment
                assert os.environ.get("EM_CACHE") == ambient
                assert os.environ.get("EM_CONFIG") == (
                    None if ambient is None else str(root / "wrong-sdk-config")
                )
        finally:
            if original_cache is None:
                os.environ.pop("EM_CACHE", None)
            else:
                os.environ["EM_CACHE"] = original_cache
            if original_config is None:
                os.environ.pop("EM_CONFIG", None)
            else:
                os.environ["EM_CONFIG"] = original_config
    print("GUI_TOOLCHAIN_CACHE_FIXTURE_OK")


if __name__ == "__main__":
    main()
