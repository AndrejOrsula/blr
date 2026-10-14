#!/usr/bin/env python3
"""Check exact GUI compiler flags and profile argument ownership."""

import json
import runpy
import shlex
import subprocess
import sys
import tempfile
from pathlib import Path

VERIFY = runpy.run_path(str(Path(__file__).with_name("verify-toolchain.py")))
BASE_FLAGS = [
    "-pthread",
    "-fexceptions",
    "-msimd128",
    "-msse4.2",
    "--use-port=emdawnwebgpu",
]


def rejects(call) -> None:
    try:
        call()
    except SystemExit:
        return
    raise AssertionError("invalid GUI profile input was accepted")


def verify_build_dependencies_root_substitution(root: Path) -> None:
    build_script = Path(__file__).with_name("build-gui.sh").read_text(encoding="utf-8")
    callsite = [
        line
        for line in build_script.splitlines()
        if '--profile-dependencies-root "$(python3' in line
    ]
    assert len(callsite) == 1, callsite
    expression_start = callsite[0].index("python3 -c '") + len("python3 -c '")
    expression_end = callsite[0].index("'", expression_start)
    expression = callsite[0][expression_start:expression_end]
    receipt = root / "configure receipt.json"
    receipt.write_text(
        json.dumps({"dependencies_root_path": str(root)}), encoding="utf-8"
    )
    actual = subprocess.check_output(
        [sys.executable, "-c", expression, str(receipt)], text=True
    ).strip()
    assert actual == str(root), (actual, root)


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-profile-root-") as temporary:
        root = Path(temporary) / "shader dependencies with spaces"
        root.mkdir()
        verify_build_dependencies_root_substitution(root)
        canonical_root = root.resolve(strict=True)
        remap = f"-ffile-prefix-map={canonical_root}=/blr-shader-dependencies"
        escaped_root = str(canonical_root).replace("\\", "\\\\").replace('"', '\\"')
        selected_flag = f'-ffile-prefix-map="{escaped_root}"=/blr-shader-dependencies'
        valid = BASE_FLAGS + [remap]
        cache = {key: shlex.join(valid) for key in ("CMAKE_C_FLAGS", "CMAKE_CXX_FLAGS")}
        cache["BLR_SHADER_PATH_REMAP_FLAG"] = selected_flag
        VERIFY["verify_profile_compiler_flags"](cache, canonical_root)

        for key in cache:
            mutations = (
                BASE_FLAGS,
                BASE_FLAGS
                + [f"-ffile-prefix-map={root}/wrong=/blr-shader-dependencies"],
                BASE_FLAGS + [remap, remap],
                BASE_FLAGS + [remap, "-DUNEXPECTED=1"],
            )
            for flags in mutations:
                invalid = cache.copy()
                invalid[key] = shlex.join(flags)
                rejects(
                    lambda invalid=invalid: VERIFY["verify_profile_compiler_flags"](
                        invalid, canonical_root
                    )
                )
        invalid_map = cache.copy()
        invalid_map["BLR_SHADER_PATH_REMAP_FLAG"] = selected_flag + "-wrong"
        rejects(
            lambda: VERIFY["verify_profile_compiler_flags"](invalid_map, canonical_root)
        )
        missing_map = cache.copy()
        missing_map.pop("BLR_SHADER_PATH_REMAP_FLAG")
        rejects(
            lambda: VERIFY["verify_profile_compiler_flags"](missing_map, canonical_root)
        )

        profile_args = tuple(
            root / name for name in ("preset", "cache", "build", "link")
        )
        assert (
            VERIFY["validate_profile_arguments"](profile_args, root) == canonical_root
        )
        rejects(
            lambda: VERIFY["validate_profile_arguments"](
                profile_args[:-1] + (None,), root
            )
        )
        rejects(
            lambda: VERIFY["validate_profile_arguments"](profile_args, root / "missing")
        )
        rejects(
            lambda: VERIFY["validate_profile_arguments"](
                profile_args, Path("relative-dependencies")
            )
        )
        rejects(lambda: VERIFY["validate_profile_arguments"](profile_args, Path("")))
        rejects(lambda: VERIFY["validate_profile_arguments"]((None,) * 4, root))
        rejects(lambda: VERIFY["validate_profile_arguments"](profile_args, None))
        assert VERIFY["validate_profile_arguments"]((None,) * 4, None) is None
    print("GUI_TOOLCHAIN_PROFILE_FIXTURE_OK")


if __name__ == "__main__":
    main()
