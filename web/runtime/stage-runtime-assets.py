#!/usr/bin/env python3
"""Stage the headless runtime asset root from the reviewed asset lock.

The lock (`runtime-assets.lock.tsv`) is the complete selection: every row is copied from the
patched Blender checkout or the verified Wasm sysroot, checked against its recorded size and
SHA-256, and nothing else is staged. The output directory holds `root/` (the `--runtime-assets`
input of configure-blender.sh) and the canonical `MANIFEST.json` beside it, whose bytes must hash
to `pins.json` `runtime_assets.manifest_sha256`. The staged tree is published by one rename, and
the strict dependency verifier's asset check runs on it before publication.
"""

from __future__ import annotations

import argparse
import ctypes
import errno
import hashlib
import importlib.util
import json
import os
import shutil
import sys
from pathlib import Path, PurePosixPath

SCRIPT_DIR = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location(
    "runtime_verifier", SCRIPT_DIR / "verify-dependencies.py"
)
assert SPEC and SPEC.loader
verifier = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verifier)

# Lock prefix -> (input name, path below that input). Longer prefixes are not nested here.
SOURCES = (
    ("5.3/COPYING", "blender-source", "COPYING"),
    ("5.3/scripts/", "blender-source", "scripts/"),
    ("5.3/datafiles/", "blender-source", "release/datafiles/"),
    ("lib/python3.13/", "sysroot", "lib/python3.13/"),
)

LFS_POINTER = b"version https://git-lfs.github.com/spec/v1\n"


def fail(message: str) -> "NoReturn":
    raise SystemExit(f"stage-runtime-assets.py: {message}")


def source_path(name: str, inputs: dict[str, Path]) -> Path:
    for prefix, input_name, replacement in SOURCES:
        exact = not prefix.endswith("/")
        if (exact and name == prefix) or (not exact and name.startswith(prefix)):
            return inputs[input_name] / (replacement + name[len(prefix) :])
    fail(f"runtime asset has no mapped source: {name}")


def publish_directory(staged: Path, output: Path) -> None:
    renameat2 = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    if renameat2 is None:
        fail("atomic no-overwrite directory publication is unavailable")
    renameat2.argtypes = [
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_uint,
    ]
    renameat2.restype = ctypes.c_int
    # RENAME_NOREPLACE: never replace an output that appeared after the absence check.
    if renameat2(-100, os.fsencode(staged), -100, os.fsencode(output), 1) != 0:
        code = ctypes.get_errno()
        if code == errno.EEXIST:
            fail(f"output directory appeared before publication: {output}")
        raise OSError(code, os.strerror(code), str(output))


def canonical_manifest(embed: str, lock: dict[str, tuple[int, str]]) -> bytes:
    files = [
        {"path": name, "bytes": size, "sha256": digest}
        for name, (size, digest) in sorted(lock.items())
    ]
    return (json.dumps({"embed": embed, "files": files}, indent=2) + "\n").encode()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--blender-source", type=Path, required=True)
    parser.add_argument("--sysroot", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--pins", type=Path, default=SCRIPT_DIR / "pins.json")
    parser.add_argument(
        "--lock", type=Path, default=SCRIPT_DIR / "runtime-assets.lock.tsv"
    )
    args = parser.parse_args()

    os.umask(0o077)
    inputs = {}
    for label, raw in (
        ("blender-source", args.blender_source),
        ("sysroot", args.sysroot),
    ):
        if not raw.is_absolute():
            fail(f"--{label} must be absolute")
        inputs[label] = raw.resolve(strict=True)
        if not inputs[label].is_dir():
            fail(f"--{label} is not a directory: {raw}")
    output = args.output
    if not output.is_absolute() or output.exists() or output.is_symlink():
        fail("--output must be an absent absolute path")
    parent = verifier.canonical(str(output.parent), "--output parent", directory=True)
    output = parent / output.name

    pins = json.loads(args.pins.read_text(encoding="utf-8"))
    asset_pins = pins["runtime_assets"]
    if verifier.sha256(args.lock) != asset_pins["lock_sha256"]:
        fail("runtime asset lock SHA-256 differs from pins.json")
    lock = verifier.read_tsv(args.lock)
    manifest = canonical_manifest(asset_pins["embed"], lock)
    digest = hashlib.sha256(manifest).hexdigest()
    if digest != asset_pins["manifest_sha256"]:
        fail(
            "canonical manifest SHA-256 differs from pins.json: "
            f"produced {digest}, pinned {asset_pins['manifest_sha256']}"
        )

    staging = output.parent / f".{output.name}.staging-{os.getpid()}"
    if staging.exists() or staging.is_symlink():
        fail(f"staging path already exists: {staging}")
    root = staging / "root"
    root.mkdir(parents=True)
    try:
        for name, (size, expected) in sorted(lock.items()):
            source = source_path(name, inputs)
            if source.is_symlink() or not source.is_file():
                fail(f"runtime asset source is missing or not a regular file: {source}")
            if source.stat().st_size != size or verifier.sha256(source) != expected:
                with source.open("rb") as stream:
                    if stream.read(len(LFS_POINTER)) == LFS_POINTER:
                        fail(
                            f"runtime asset source is an unhydrated Git LFS pointer: {name} "
                            "(acquire the checkout with acquire-blender-source.sh)"
                        )
                fail(f"runtime asset source differs from the lock: {name} ({source})")
            target = root / PurePosixPath(name)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)
        (staging / "MANIFEST.json").write_bytes(manifest)
        verifier.verify_assets(root, pins, args.lock)
        publish_directory(staging, output)
    except BaseException:
        shutil.rmtree(staging, ignore_errors=True)
        raise
    print(
        f"RUNTIME_ASSETS_OK files={len(lock)} manifest_sha256={digest} root={output / 'root'}"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
