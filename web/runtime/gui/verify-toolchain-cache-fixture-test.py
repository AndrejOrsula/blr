#!/usr/bin/env python3
"""Check GUI toolchain verification binds emcc to its selected SDK/cache."""

import json
import os
import runpy
import subprocess
import tempfile
from pathlib import Path

VERIFY = runpy.run_path(str(Path(__file__).with_name("verify-toolchain.py")))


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


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-toolchain-cache-") as temporary:
        root = Path(temporary)
        check_direct_activation_sites(root)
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
            "print('emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) 6.0.1 (fixture)')\n",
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
                assert "6.0.1" in actual, actual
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
