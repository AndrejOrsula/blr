#!/usr/bin/env python3
"""Round-trip the GUI bridge attestation writer through the GUI toolchain verifier."""

import hashlib
import json
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

GUI_ROOT = Path(__file__).resolve().parent
WRITER = GUI_ROOT / "write-bridge-attestation.py"
TOOLCHAIN = runpy.run_path(str(GUI_ROOT / "verify-toolchain.py"))
RUNTIME = GUI_ROOT.parent
PINS = TOOLCHAIN["PINS"]


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def write(path: Path, data: str) -> Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data, encoding="utf-8")
    return path


def adapter_text(emsdk: Path, cache: Path, *, export_first: bool = False) -> str:
    source = f"source '{emsdk / 'emsdk_env.sh'}' >/dev/null 2>&1\n"
    export = f"export EM_CACHE='{cache}'\n"
    body = export + source if export_first else source + export
    return "#!/usr/bin/env bash\nset -euo pipefail\n" + body + 'exec "$@"\n'


def run(base: Path, output: Path, **overrides: Path) -> subprocess.CompletedProcess:
    paths = {
        "archive": base / "cache/libblr_browser_scene_bridge.a",
        "receipt": base / "cache/bridge-staticlib-receipt.json",
        "rust-root": base / "rust",
        "emsdk": base / "emsdk",
        "adapter": base / "cache/gui-bridge-environment.sh",
        "bridge-em-cache": base / "bridge-cache",
        **{key.replace("_", "-"): value for key, value in overrides.items()},
    }
    command = [sys.executable, str(WRITER), "--output", str(output)]
    for key, value in paths.items():
        command += [f"--{key}", str(value)]
    return subprocess.run(command, capture_output=True, text=True, check=False)


def rejected(result: subprocess.CompletedProcess, expected: str, output: Path) -> None:
    assert result.returncode != 0, result
    assert expected in result.stderr, (expected, result.stderr)
    assert not output.exists(), output


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-bridge-attestation-") as raw:
        base = Path(raw).resolve()
        rust = base / "rust"
        write(rust / "bin/rustc", "fake rustc\n")
        library_lock = write(
            rust / "lib/rustlib/src/rust/library/Cargo.lock", "# library\n"
        )
        emsdk = base / "emsdk"
        write(emsdk / "emsdk_env.sh", "# env\n")
        (emsdk / "upstream/emscripten/cache").mkdir(parents=True)
        bridge_cache = base / "bridge-cache"
        bridge_cache.mkdir()
        gui_cache = base / "gui-cache"
        gui_cache.mkdir()
        archive = base / "cache/libblr_browser_scene_bridge.a"
        archive.parent.mkdir()
        archive.write_bytes(b"!<arch>\nfake bridge\n")
        rust_pins = PINS["rust"]
        em = PINS["emscripten"]
        receipt = base / "cache/bridge-staticlib-receipt.json"
        receipt_payload = {
            "schema": "blr-bridge-staticlib-v1",
            "archive": {"size": archive.stat().st_size, "sha256": digest(archive)},
            "inputs": {
                "build_script_sha256": digest(RUNTIME / "build-bridge-staticlib.sh"),
                "bridge_cargo_toml_sha256": digest(
                    RUNTIME.parent / "bridge/Cargo.toml"
                ),
                "bridge_cargo_lock_sha256": digest(
                    RUNTIME.parent / "bridge/Cargo.lock"
                ),
                "bridge_lib_rs_sha256": digest(RUNTIME.parent / "bridge/src/lib.rs"),
                "rust_library_cargo_lock_sha256": digest(library_lock),
                "workspace_production_sources_sha256": TOOLCHAIN["HELPERS"][
                    "production_source_closure_sha256"
                ](),
            },
            "toolchain": {
                "emsdk_path": str(emsdk),
                "emsdk_upstream_tree_sha256": em["distribution_tree_sha256"][
                    "upstream"
                ],
                "emsdk_node_tree_sha256": em["distribution_tree_sha256"]["node"],
                "rustc_commit": rust_pins["rustc_commit"],
                "emsdk_source_commit": em["emsdk_source_commit"],
                "resolved_sdk_commit": em["resolved_sdk_commit"],
                "llvm_commit": em["llvm_commit"],
                "rust_lib_tree_sha256": rust_pins["rust_lib_tree_sha256"],
                "rustlib_tree_sha256": rust_pins["rustlib_tree_sha256"],
            },
        }
        receipt.write_text(
            json.dumps(receipt_payload, indent=2) + "\n", encoding="utf-8"
        )
        adapter = write(
            base / "cache/gui-bridge-environment.sh", adapter_text(emsdk, bridge_cache)
        )

        output = base / "cache/gui-bridge-attestation.json"
        result = run(base, output)
        assert result.returncode == 0, result
        assert (
            f"GUI_BRIDGE_ATTESTATION_OK archive_sha256={digest(archive)}"
            in result.stdout
        )
        assert output.stat().st_mode & 0o077 == 0, oct(output.stat().st_mode)
        TOOLCHAIN["verify_attestation"](
            output, archive, receipt, rust, emsdk, gui_cache
        )

        # The GUI build rejects its own cache as the bridge cache.
        try:
            TOOLCHAIN["verify_attestation"](
                output, archive, receipt, rust, emsdk, bridge_cache
            )
        except SystemExit as error:
            assert "must be separate private trees" in str(error), error
        else:
            raise AssertionError("shared GUI and bridge cache was accepted")

        rejected(
            run(base, output),
            "--output must be an absent absolute path",
            base / "absent",
        )

        again = base / "cache/again.json"
        sdk_cache = emsdk / "upstream/emscripten/cache"
        nested = sdk_cache / "bridge"
        nested.mkdir()
        write(base / "cache/nested.sh", adapter_text(emsdk, nested))
        rejected(
            run(base, again, bridge_em_cache=nested, adapter=base / "cache/nested.sh"),
            "overlaps the pinned SDK cache",
            again,
        )

        write(
            base / "cache/reordered.sh",
            adapter_text(emsdk, bridge_cache, export_first=True),
        )
        rejected(
            run(base, again, adapter=base / "cache/reordered.sh"),
            "must source the SDK and then export the bridge Emscripten cache",
            again,
        )

        stale = base / "cache/stale-receipt.json"
        stale.write_text(
            json.dumps({**receipt_payload, "archive": {"size": 1, "sha256": "0" * 64}}),
            encoding="utf-8",
        )
        rejected(
            run(base, again, receipt=stale), "receipt does not match archive", again
        )

        # Changing the adapter after attestation invalidates it.
        adapter.write_text(
            adapter.read_text(encoding="utf-8") + "# edited\n", encoding="utf-8"
        )
        try:
            TOOLCHAIN["verify_attestation"](
                output, archive, receipt, rust, emsdk, gui_cache
            )
        except SystemExit as error:
            assert "environment adapter bytes changed" in str(error), error
        else:
            raise AssertionError("edited adapter was accepted")
    print("GUI bridge attestation fixture: PASS")


if __name__ == "__main__":
    main()
