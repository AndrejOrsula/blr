#!/usr/bin/env python3
"""Verify the exact private input closure for the Blender Wasm runtime build."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
from collections.abc import Callable
from pathlib import Path, PurePosixPath

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parents[1]
# CPython's configured prefix; the sysroot tree is pinned as if installed there.
SYSROOT_LOGICAL_ROOT = "/assets"


def fail(message: str) -> "NoReturn":
    raise SystemExit(message)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def relocated_sha256(path: Path, physical: bytes, logical: bytes) -> tuple[int, str]:
    data = path.read_bytes().replace(physical, logical)
    return len(data), hashlib.sha256(data).hexdigest()


def require_bytecode_cache(cache: Path, root: Path) -> None:
    """Fail unless a skipped `__pycache__` is a real directory holding only regular files."""
    rel = cache.relative_to(root).as_posix()
    if cache.is_symlink() or not cache.is_dir():
        fail(
            f"distribution tree has a symlinked or non-directory bytecode cache: {rel}"
        )
    for entry in sorted(cache.iterdir()):
        info = entry.lstat()
        if not stat.S_ISREG(info.st_mode):
            fail(
                "distribution bytecode cache holds a link, directory or special file: "
                f"{entry.relative_to(root).as_posix()}"
            )
        if stat.S_IMODE(info.st_mode) & stat.S_IWOTH:
            fail(
                "distribution tree entry is world-writable: "
                f"{entry.relative_to(root).as_posix()}"
            )


# rustup's installation records in `lib/rustlib`: the installed component list in install order
# (`components`, `multirust-config.toml`), the downloaded channel manifest, the installer version
# and one file list per component (`manifest-*`). No build reads them, and a fresh install of the
# same components records them differently, so the Rust toolchain tree pins exclude them and,
# like the other installed SDKs, hash modes independently of the installing umask.
RUSTUP_RECORDS = frozenset(
    {
        "components",
        "multirust-channel-manifest.toml",
        "multirust-config.toml",
        "rust-installer-version",
    }
)


def is_rustup_record(rel: str) -> bool:
    """Whether `rel`, relative to `lib/rustlib`, names one of rustup's installation records."""
    return rel in RUSTUP_RECORDS or ("/" not in rel and rel.startswith("manifest-"))


# Emscripten writes `sanity.txt` into whichever cache an `emcc` run uses, naming the SDK's
# absolute path. The recipes always select a separate private `EM_CACHE`, so the SDK's own cache
# is never read; a marker an earlier unisolated run left there names only where that SDK was
# installed, and the upstream tree pin excludes it so a fresh install at any path reproduces it.
EMSDK_UPSTREAM_SKIPPED_FILES = frozenset({"emscripten/cache/sanity.txt"})


def emsdk_upstream_tree_sha256(upstream: Path) -> str:
    """The distribution tree pin of an Emscripten SDK's `upstream/` directory."""
    return tree_sha256(
        upstream,
        distribution=True,
        skip_file=lambda rel: rel in EMSDK_UPSTREAM_SKIPPED_FILES,
    )


def tree_sha256(
    root: Path,
    *,
    distribution: bool = False,
    logical_root: str | None = None,
    skip_file: Callable[[str], bool] | None = None,
) -> str:
    """Hash path, type, mode, size, contents or link text for every tree entry.

    `logical_root` hashes the tree as if it were installed there: every occurrence of the root's
    physical path in file contents and link text counts as `logical_root`. Installed pkg-config
    and CMake metadata name the sysroot's absolute path, so this keeps the pinned sysroot identity
    independent of the private cache location.

    `distribution=True` identifies an installed SDK rather than an owned build tree. `emcc` is a
    Python program whose runs write `__pycache__` beside the SDK sources, and the install keeps
    the archive modes only as far as the installing umask allows. Neither changes what the SDK
    contains, so that mode skips `__pycache__` directories and records each mode as 755 or 644
    from its owner-execute bit. A skipped cache must still be a real directory of regular files:
    a symlinked `__pycache__` or a link, subdirectory or special file inside one could point the
    interpreter at bytecode outside the tree, so it is rejected.

    `skip_file` omits regular files whose root-relative POSIX path it accepts. An accepted path
    that is a directory, link or special file is still hashed (or rejected), so a skip never hides
    anything but a plain file.
    """
    root = root.resolve(strict=True)
    physical = os.fsencode(root)
    logical = os.fsencode(logical_root) if logical_root is not None else None
    rows: list[bytes] = []
    for current, dirs, files in os.walk(root, followlinks=False):
        base = Path(current)
        if distribution:
            for name in [name for name in dirs if name == "__pycache__"]:
                require_bytecode_cache(base / name, root)
            dirs[:] = [name for name in dirs if name != "__pycache__"]
        dirs.sort()
        entries = sorted(
            [*(base / name for name in dirs), *(base / name for name in files)]
        )
        dirs[:] = [name for name in dirs if not (base / name).is_symlink()]
        for path in entries:
            rel = path.relative_to(root).as_posix()
            info = path.lstat()
            mode = stat.S_IMODE(info.st_mode)
            if distribution and not stat.S_ISLNK(info.st_mode):
                if mode & stat.S_IWOTH:
                    fail(f"distribution tree entry is world-writable: {rel}")
                mode = 0o755 if mode & stat.S_IXUSR else 0o644
            if stat.S_ISLNK(info.st_mode):
                target = os.readlink(path)
                try:
                    path.resolve(strict=True).relative_to(root)
                except (OSError, ValueError):
                    fail(f"tree contains an external or dangling symlink: {rel}")
                if logical is not None:
                    target = os.fsdecode(os.fsencode(target).replace(physical, logical))
                rows.append(f"L\t{mode:o}\t{rel}\t{target}\n".encode())
            elif stat.S_ISDIR(info.st_mode):
                rows.append(f"D\t{mode:o}\t{rel}\n".encode())
            elif stat.S_ISREG(info.st_mode):
                if skip_file is not None and skip_file(rel):
                    continue
                size, digest = (
                    (info.st_size, sha256(path))
                    if logical is None
                    else relocated_sha256(path, physical, logical)
                )
                rows.append(f"F\t{mode:o}\t{rel}\t{size}\t{digest}\n".encode())
            else:
                fail(f"tree contains a special file: {rel}")
    return hashlib.sha256(b"".join(rows)).hexdigest()


def rust_toolchain_tree_sha256(rust: Path) -> tuple[str, str]:
    """The `lib/` and `lib/rustlib/` tree pins of a Rust toolchain root (see RUSTUP_RECORDS)."""
    lib = tree_sha256(
        rust / "lib",
        distribution=True,
        skip_file=lambda rel: rel.startswith("rustlib/")
        and is_rustup_record(rel.removeprefix("rustlib/")),
    )
    rustlib = tree_sha256(
        rust / "lib/rustlib", distribution=True, skip_file=is_rustup_record
    )
    return lib, rustlib


def emsdk_node_root(emsdk: Path, pins: dict) -> Path:
    """Return the pinned Node installation root within the Emscripten SDK."""
    version = pins["emscripten"]["node_version"].removeprefix("v")
    relative = PurePosixPath(f"node/{version}_64bit")
    if "/" in version or version in {"", ".", ".."}:
        fail("Emscripten Node version pin is not a valid installation path")
    return emsdk.joinpath(*relative.parts)


def observed_bridge_toolchain(emsdk: Path, rust: Path, pins: dict) -> dict[str, str]:
    """Return the identities of the exact SDK and Rust trees consumed by the bridge recipe."""
    rust_lib_tree, rustlib_tree = rust_toolchain_tree_sha256(rust)
    return {
        "emsdk_path": str(emsdk.resolve(strict=True)),
        "emsdk_upstream_tree_sha256": emsdk_upstream_tree_sha256(emsdk / "upstream"),
        "emsdk_node_tree_sha256": tree_sha256(
            emsdk_node_root(emsdk, pins), distribution=True
        ),
        "rust_lib_tree_sha256": rust_lib_tree,
        "rustlib_tree_sha256": rustlib_tree,
    }


def verify_observed_bridge_toolchain(
    receipt: dict[str, object], emsdk: Path, rust: Path, pins: dict
) -> None:
    toolchain = receipt.get("toolchain")
    if not isinstance(toolchain, dict):
        fail("bridge staticlib receipt toolchain identity mismatch")
    if toolchain.get("emsdk_path") != str(emsdk.resolve(strict=True)):
        fail("bridge staticlib receipt emsdk path mismatch")
    observed = observed_bridge_toolchain(emsdk, rust, pins)
    for key in (
        "emsdk_upstream_tree_sha256",
        "emsdk_node_tree_sha256",
        "rust_lib_tree_sha256",
        "rustlib_tree_sha256",
    ):
        if toolchain.get(key) != observed[key]:
            fail(f"bridge staticlib receipt {key} mismatch")


def require_tree_pin(actual: str, expected: str, label: str) -> None:
    if actual != expected:
        fail(f"{label} distribution tree mismatch: {actual}")


def verify_wasm32_member_headers(output: str, label: str) -> None:
    blocks = [block for block in output.split("\n\n") if block.startswith("File: ")]
    if not blocks:
        fail(f"{label} archive has no readable members")
    for block in blocks:
        if (
            "Format: WASM" not in block
            or "Arch: wasm32" not in block
            or "AddressSize: 32bit" not in block
        ):
            fail(f"{label} archive has a non-wasm32 member: {block.splitlines()[0]}")


def production_source_closure_sha256() -> str:
    files = {
        REPO_ROOT / "Cargo.toml",
        REPO_ROOT / "README.md",
        REPO_ROOT / "crates/blr/Cargo.toml",
        REPO_ROOT / "crates/blr/build.rs",
        REPO_ROOT / "crates/blr_sys/Cargo.toml",
        REPO_ROOT / "crates/blr_sys/build.rs",
        REPO_ROOT / "crates/blr_sys/generated/blr.rs",
        REPO_ROOT / "web/bridge/Cargo.toml",
        REPO_ROOT / "web/bridge/Cargo.lock",
        REPO_ROOT / "web/bridge/build.rs",
    }
    for directory in (
        REPO_ROOT / "crates/blr/src",
        REPO_ROOT / "crates/blr_sys/src",
        REPO_ROOT / "web/bridge/src",
    ):
        if not directory.is_dir():
            fail(f"native source closure is missing: {directory}")
        for path in directory.rglob("*"):
            if path.is_symlink():
                fail(
                    f"native source closure contains a symlink: {path.relative_to(REPO_ROOT)}"
                )
            if path.is_file():
                files.add(path)
    digest = hashlib.sha256()
    for path in sorted(files, key=lambda item: item.relative_to(REPO_ROOT).as_posix()):
        if not path.is_file() or path.is_symlink():
            fail(f"native source closure input is missing or unsafe: {path}")
        relative = path.relative_to(REPO_ROOT).as_posix()
        digest.update(f"{relative}\t{path.stat().st_size}\t{sha256(path)}\n".encode())
    return digest.hexdigest()


def bridge_staticlib_receipt_inputs(rust: Path) -> dict[str, str]:
    return {
        "build_script_sha256": sha256(SCRIPT_DIR / "build-bridge-staticlib.sh"),
        "bridge_cargo_toml_sha256": sha256(REPO_ROOT / "web/bridge/Cargo.toml"),
        "bridge_cargo_lock_sha256": sha256(REPO_ROOT / "web/bridge/Cargo.lock"),
        "bridge_lib_rs_sha256": sha256(REPO_ROOT / "web/bridge/src/lib.rs"),
        "rust_library_cargo_lock_sha256": sha256(
            rust / "lib/rustlib/src/rust/library/Cargo.lock"
        ),
        "workspace_production_sources_sha256": production_source_closure_sha256(),
    }


def verify_bridge_staticlib_receipt_inputs(receipt: dict, rust: Path) -> None:
    if receipt.get("inputs") != bridge_staticlib_receipt_inputs(rust):
        fail("bridge staticlib receipt source inputs mismatch")


def run(
    *args: str,
    stderr_to_stdout: bool = True,
    env: dict[str, str] | None = None,
) -> str:
    try:
        stderr = subprocess.STDOUT if stderr_to_stdout else None
        return subprocess.check_output(args, text=True, stderr=stderr, env=env).strip()
    except (OSError, subprocess.CalledProcessError) as exc:
        fail(f"command failed: {args[0]} ({exc})")


def require_emcc_version(
    emcc_path: Path, pinned_version: str, em_config_path: Path
) -> None:
    expected = (
        "emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) "
        + pinned_version
    )
    env = os.environ.copy()
    env["EM_CONFIG"] = str(em_config_path)
    env.pop("EMCC_SKIP_SANITY_CHECK", None)
    sdk_root = em_config_path.resolve(strict=True).parent
    temp_parent = Path(tempfile.gettempdir()).resolve(strict=True)
    try:
        temp_parent.relative_to(sdk_root)
    except ValueError:
        pass
    else:
        fail("temporary Emscripten cache parent resolves inside pinned SDK")
    with tempfile.TemporaryDirectory(
        prefix="blr-emcc-version-cache-", dir=temp_parent
    ) as cache:
        env["EM_CACHE"] = cache
        actual = run(str(emcc_path), "--version", stderr_to_stdout=False, env=env)
    if not actual.splitlines() or actual.splitlines()[0] != expected:
        fail("Emscripten compiler version mismatch")


def require_llvm_tool_commit(tool_path: Path, pinned_commit: str, label: str) -> None:
    actual = run(str(tool_path), "--version", stderr_to_stdout=False)
    first_line = actual.splitlines()[0] if actual.splitlines() else ""
    if pinned_commit not in first_line:
        observed = first_line if first_line else "<empty stdout>"
        fail(
            f"Emscripten {label} version mismatch: expected {pinned_commit}, got {observed}"
        )


def canonical(path: str, label: str, *, directory: bool | None = None) -> Path:
    raw = Path(path)
    if not raw.is_absolute():
        fail(f"{label} must be absolute: {path}")
    try:
        resolved = raw.resolve(strict=True)
    except OSError as exc:
        fail(f"{label} does not exist: {path}: {exc}")
    if directory is True and not resolved.is_dir():
        fail(f"{label} is not a directory: {resolved}")
    if directory is False and not resolved.is_file():
        fail(f"{label} is not a regular file: {resolved}")
    try:
        resolved.relative_to(REPO_ROOT)
    except ValueError:
        pass
    else:
        fail(f"{label} must resolve outside the checkout: {resolved}")
    if raw != resolved:
        fail(f"{label} must be passed as its canonical path: {path}")
    return resolved


def verify_cache_marker(cache: Path) -> None:
    marker = cache / ".blr-runtime-cache-v1"
    if marker.is_symlink() or not marker.is_file() or marker.read_bytes() != b"":
        fail("cache root is not marked as privately owned")


def receipt_output_path(path: str, cache: Path) -> Path:
    raw = Path(path)
    if not raw.is_absolute():
        fail("verification receipt path must be absolute")
    output = raw.resolve(strict=False)
    if raw != output:
        fail("verification receipt path must be canonical")
    try:
        output.relative_to(cache)
    except ValueError:
        fail("verification receipt must be inside the private cache root")
    if output.exists() or output.is_symlink():
        fail("verification receipt must be an absent absolute path")
    return output


def read_tsv(path: Path) -> dict[str, tuple[int, str]]:
    rows: dict[str, tuple[int, str]] = {}
    lines = path.read_text(encoding="utf-8").splitlines()
    if not lines or lines[0] != "path\tbytes\tsha256":
        fail(f"invalid runtime asset lock header: {path}")
    for line_number, line in enumerate(lines[1:], 2):
        fields = line.split("\t")
        if len(fields) != 3:
            fail(f"invalid runtime asset lock row {line_number}")
        name, size_text, digest = fields
        rel = PurePosixPath(name)
        if rel.is_absolute() or ".." in rel.parts or "\\" in name or name in rows:
            fail(f"unsafe or duplicate runtime asset path: {name}")
        try:
            size = int(size_text)
        except ValueError:
            fail(f"invalid runtime asset byte count: {name}")
        if (
            size < 0
            or len(digest) != 64
            or any(c not in "0123456789abcdef" for c in digest)
        ):
            fail(f"invalid runtime asset digest: {name}")
        rows[name] = (size, digest)
    return rows


def verify_assets(
    asset_root: Path, pins: dict, lock_path: Path | None = None
) -> tuple[str, int]:
    asset_root = canonical(str(asset_root), "runtime-assets", directory=True)
    manifest_path = asset_root.parent / "MANIFEST.json"
    lock_path = lock_path or SCRIPT_DIR / "runtime-assets.lock.tsv"
    if manifest_path.is_symlink() or not manifest_path.is_file():
        fail(f"runtime asset manifest is missing: {manifest_path}")
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    if sha256(manifest_path) != pins["runtime_assets"]["manifest_sha256"]:
        fail("runtime asset manifest SHA-256 mismatch")
    if manifest.get("embed") != pins["runtime_assets"]["embed"]:
        fail("runtime asset embed mapping mismatch")
    lock = read_tsv(lock_path)
    manifest_rows: dict[str, tuple[int, str]] = {}
    for item in manifest.get("files", []):
        name = item.get("path")
        size = item.get("bytes")
        digest = item.get("sha256")
        if not isinstance(name, str) or name in manifest_rows:
            fail(f"invalid or duplicate asset manifest path: {name!r}")
        if (
            not isinstance(size, int)
            or isinstance(size, bool)
            or not isinstance(digest, str)
        ):
            fail(f"invalid runtime asset manifest metadata: {name}")
        manifest_rows[name] = (size, digest)
    if manifest_rows != lock:
        fail("runtime asset manifest entries differ from the reviewed asset lock")

    actual: set[str] = set()
    expected_dirs = {
        parent.as_posix()
        for name in lock
        for parent in PurePosixPath(name).parents
        if parent.as_posix() != "."
    }
    actual_dirs: set[str] = set()
    for current, dirs, files in os.walk(asset_root, followlinks=False):
        base = Path(current)
        for name in dirs:
            path = base / name
            rel = path.relative_to(asset_root).as_posix()
            if path.is_symlink():
                fail(f"runtime assets contain a symlink: {rel}")
            if rel not in expected_dirs:
                fail(f"unexpected runtime asset directory: {rel}")
            actual_dirs.add(rel)
        for name in files:
            path = base / name
            rel = path.relative_to(asset_root).as_posix()
            if path.is_symlink() or not path.is_file():
                fail(f"runtime asset is not a regular file: {rel}")
            expected = lock.get(rel)
            if expected is None:
                fail(f"unexpected runtime asset: {rel}")
            size, digest = expected
            if path.stat().st_size != size or sha256(path) != digest:
                fail(f"runtime asset content mismatch: {rel}")
            actual.add(rel)
    missing = sorted(lock.keys() - actual)
    if missing:
        fail(f"missing runtime assets: {', '.join(missing[:8])}")
    if actual_dirs != expected_dirs:
        fail("runtime asset parent-directory enumeration mismatch")
    return sha256(manifest_path), len(actual)


def verify_receipt(path: Path, schema: str, output: Path, pins: dict) -> dict:
    path = canonical(str(path), "build receipt", directory=False)
    if not path.is_file():
        fail(f"required build receipt is missing: {path}")
    receipt = json.loads(path.read_text(encoding="utf-8"))
    if receipt.get("schema") != schema:
        fail(f"unexpected receipt schema: {path}")
    recorded = receipt.get("archive", receipt.get("output", receipt.get("python", {})))
    if recorded.get("size") != output.stat().st_size or recorded.get(
        "sha256"
    ) != sha256(output):
        fail(f"receipt does not match output: {output}")
    return receipt


def verify_host_tools(pins: dict) -> None:
    for name, pin in pins["host_tools"].items():
        if name in {"shader_compiler", "shader_tool"}:
            # The pinned static shader producer may live in a compiler container. Its receipt
            # binds the compiler identity; consumers need only verify the receipt and artifact.
            continue
        path = Path(pin["path"])
        if not path.is_file() or sha256(path) != pin["sha256"]:
            fail(f"pinned host tool mismatch: {name}")
        if (
            name == "gcc"
            and run(str(path), "--version").splitlines()[0] != pin["version"]
        ):
            fail(f"pinned host compiler version mismatch: {name}")
        if name in {"cmake", "make", "gcc"}:
            resolved = shutil.which(name)
            if resolved is None or Path(resolved).resolve() != path.resolve():
                fail(f"PATH does not select the pinned host tool: {name}")
        if name == "gcc":
            resolved_cc = shutil.which("cc")
            if resolved_cc is None or Path(resolved_cc).resolve() != path.resolve():
                fail("PATH does not select the pinned host C compiler for cc")


def verify_host_shader_tool_receipt(
    receipt_path: Path,
    tool: Path,
    source_revision: str,
    pins: dict,
    build_script_sha256: str,
) -> dict:
    receipt = verify_receipt(receipt_path, "blr-host-shader-tool-v1", tool, pins)
    if receipt.get("source_revision") != source_revision:
        fail("host shader receipt Blender source identity mismatch")
    if receipt.get("build_script_sha256") != build_script_sha256:
        fail("host shader receipt build script identity mismatch")
    compiler = pins["host_tools"]["shader_compiler"]
    if (
        receipt.get("compiler_path") != compiler["path"]
        or receipt.get("compiler_version") != compiler["version"]
        or receipt.get("compiler_sha256") != compiler["sha256"]
    ):
        fail("host shader receipt compiler identity mismatch")
    tool_pin = pins["host_tools"]["shader_tool"]
    if receipt.get("output", {}).get("sha256") != tool_pin["sha256"]:
        fail("host shader receipt output identity mismatch")
    return receipt


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-closure-sha256", action="store_true")
    for name in (
        "cache-root",
        "emsdk",
        "rust-root",
        "sysroot",
        "python-native",
        "runtime-assets",
        "blender-source",
        "python-native-receipt",
        "rust-staticlib",
        "host-shader-tool",
        "receipt",
        "bridge-receipt",
        "host-shader-receipt",
    ):
        parser.add_argument(f"--{name}")
    args = parser.parse_args()
    if args.source_closure_sha256:
        print(production_source_closure_sha256())
        return
    for name in (
        "cache_root",
        "emsdk",
        "rust_root",
        "sysroot",
        "python_native",
        "runtime_assets",
        "blender_source",
    ):
        if not getattr(args, name):
            fail(f"missing --{name.replace('_', '-')}")

    pins = json.loads((SCRIPT_DIR / "pins.json").read_text(encoding="utf-8"))
    if (
        sha256(SCRIPT_DIR / "dependencies/dependency-manifest.tsv")
        != pins["dependency_manifest_sha256"]
    ):
        fail("dependency archive manifest SHA-256 mismatch")
    verify_host_tools(pins)
    cache = canonical(args.cache_root, "cache-root", directory=True)
    verify_cache_marker(cache)
    emsdk = canonical(args.emsdk, "emsdk", directory=True)
    rust = canonical(args.rust_root, "rust-root", directory=True)
    sysroot = canonical(args.sysroot, "sysroot", directory=True)
    python_native = canonical(args.python_native, "python-native", directory=False)
    blender = canonical(args.blender_source, "blender-source", directory=True)

    em = pins["emscripten"]
    node_root = emsdk_node_root(emsdk, pins)
    if run("git", "-C", str(emsdk), "rev-parse", "HEAD") != em["emsdk_source_commit"]:
        fail("emsdk source revision mismatch")
    if run("git", "-C", str(emsdk), "diff", "--quiet", "HEAD", "--") != "":
        fail("emsdk tracked source contains local modifications")
    for key, path in {
        "emsdk_driver": emsdk / "emsdk",
        "emsdk_env": emsdk / "emsdk_env.sh",
        "emcc_py": emsdk / "upstream/emscripten/emcc.py",
        "clang": emsdk / "upstream/bin/clang",
        "wasm_ld": emsdk / "upstream/bin/wasm-ld",
        "node": node_root / "bin/node",
    }.items():
        if sha256(path) != em["tool_sha256"][key]:
            fail(f"Emscripten {key} SHA-256 mismatch")
    if sha256(emsdk / ".emscripten") != em["activation_config_sha256"]:
        fail("Emscripten activation configuration SHA-256 mismatch")
    if run(str(node_root / "bin/node"), "--version") != em["node_version"]:
        fail("Emscripten Node version mismatch")
    require_emcc_version(
        emsdk / "upstream/emscripten/emcc",
        em["emcc_version"],
        emsdk / ".emscripten",
    )
    require_llvm_tool_commit(
        emsdk / "upstream/bin/clang", em["llvm_commit"], "LLVM/clang"
    )
    require_llvm_tool_commit(
        emsdk / "upstream/bin/wasm-ld", em["llvm_commit"], "LLD/wasm-ld"
    )
    if (
        emsdk / "upstream/.emsdk_version"
    ).read_text().strip() != f"releases-{em['resolved_sdk_commit']}-64bit":
        fail("Emscripten resolved SDK release identity mismatch")
    for key, actual in (
        ("upstream", emsdk_upstream_tree_sha256(emsdk / "upstream")),
        ("node", tree_sha256(node_root, distribution=True)),
    ):
        require_tree_pin(
            actual, em["distribution_tree_sha256"][key], f"Emscripten {key}"
        )

    rust_pin = pins["rust"]
    rustc = rust / "bin/rustc"
    cargo = rust / "bin/cargo"
    if run(str(rustc), "--version") != f"rustc {rust_pin['rustc_version']}":
        fail("Rust compiler version mismatch")
    verbose = run(str(rustc), "--version", "--verbose")
    if f"commit-hash: {rust_pin['rustc_commit']}" not in verbose.splitlines():
        fail("Rust compiler commit mismatch")
    if run(str(cargo), "--version") != f"cargo {rust_pin['cargo_version']}":
        fail("Cargo version mismatch")
    for key, path in (("rustc", rustc), ("cargo", cargo)):
        if sha256(path) != rust_pin["tool_sha256"][key]:
            fail(f"Rust {key} SHA-256 mismatch")
    actual_lib_tree, actual_rust_tree = rust_toolchain_tree_sha256(rust)
    require_tree_pin(
        actual_lib_tree, rust_pin["rust_lib_tree_sha256"], "Rust compiler library"
    )
    require_tree_pin(actual_rust_tree, rust_pin["rustlib_tree_sha256"], "Rust rustlib")

    py = pins["cpython"]
    python_receipt_path = (
        Path(args.python_native_receipt)
        if args.python_native_receipt
        else cache / "python-native-receipt.json"
    )
    python_receipt = verify_receipt(
        python_receipt_path, "blr-native-python-v1", python_native, pins
    )
    if python_receipt.get("python_version") != py["version"]:
        fail("native CPython receipt version mismatch")
    expected_python_inputs = {
        "cpython_archive_sha256": py["archive_sha256"],
        "build_script_sha256": sha256(SCRIPT_DIR / "python/build-cpython.sh"),
    }
    if python_receipt.get("inputs") != expected_python_inputs:
        fail("native CPython receipt source inputs mismatch")
    compiler = pins["host_tools"]["gcc"]
    if python_receipt.get("compiler") != {
        "path": compiler["path"],
        "version": compiler["version"],
        "sha256": compiler["sha256"],
    }:
        fail("native CPython receipt compiler identity mismatch")
    if run(str(python_native), "--version") != f"Python {py['version']}":
        fail("native CPython version mismatch")
    for rel, expected in py["verified_wasm_inputs"].items():
        path = sysroot / (
            "include/python3.13/pyconfig.h" if rel == "pyconfig.h" else f"lib/{rel}"
        )
        if sha256(path) != expected:
            fail(f"CPython {rel} SHA-256 mismatch")
    require_tree_pin(
        tree_sha256(sysroot, logical_root=SYSROOT_LOGICAL_ROOT),
        py["sysroot_tree_sha256"],
        "Wasm sysroot",
    )
    if (
        "#define SIZEOF_VOID_P 4"
        not in (sysroot / "include/python3.13/pyconfig.h").read_text()
    ):
        fail("CPython pyconfig.h is not wasm32")

    source_pin = pins["blender"]
    if run("git", "-C", str(blender), "rev-parse", "HEAD") != source_pin["revision"]:
        fail("Blender source revision mismatch")
    run(str(SCRIPT_DIR / "verify-patched-source.sh"), str(blender))

    lock_path = SCRIPT_DIR / "runtime-assets.lock.tsv"
    if sha256(lock_path) != pins["runtime_assets"]["lock_sha256"]:
        fail("reviewed runtime asset lock SHA-256 mismatch")
    manifest_sha, asset_count = verify_assets(Path(args.runtime_assets), pins)
    llvm_readobj = emsdk / "upstream/bin/llvm-readobj"
    archives = sorted(sysroot.rglob("*.a"))
    if not archives:
        fail("sysroot contains no static archives")
    for archive in archives:
        verify_wasm32_member_headers(
            run(str(llvm_readobj), "--file-headers", str(archive)), str(archive)
        )

    results: dict[str, object] = {
        "schema": "blr-runtime-dependency-verification-v1",
        "pins_sha256": sha256(SCRIPT_DIR / "pins.json"),
        "blender_revision": source_pin["revision"],
        "blender_tracked_patch_sha256": source_pin["patch"]["tracked_diff_sha256"],
        "emsdk_source_commit": em["emsdk_source_commit"],
        "resolved_sdk_commit": em["resolved_sdk_commit"],
        "llvm_commit": em["llvm_commit"],
        "rustc_commit": rust_pin["rustc_commit"],
        "native_python_sha256": sha256(python_native),
        "sysroot_tree_sha256": py["sysroot_tree_sha256"],
        "runtime_asset_manifest_sha256": manifest_sha,
        "runtime_asset_count": asset_count,
        "wasm32_archive_count": len(archives),
    }

    if args.rust_staticlib:
        archive = canonical(args.rust_staticlib, "rust-staticlib", directory=False)
        receipt_path = (
            Path(args.bridge_receipt)
            if args.bridge_receipt
            else cache / "bridge-staticlib-receipt.json"
        )
        receipt = verify_receipt(receipt_path, "blr-bridge-staticlib-v1", archive, pins)
        verify_observed_bridge_toolchain(receipt, emsdk, rust, pins)
        verify_bridge_staticlib_receipt_inputs(receipt, rust)
        tool = receipt.get("toolchain")
        expected_toolchain = {
            "rustc_commit": rust_pin["rustc_commit"],
            "emsdk_source_commit": em["emsdk_source_commit"],
            "resolved_sdk_commit": em["resolved_sdk_commit"],
            "llvm_commit": em["llvm_commit"],
            "rust_lib_tree_sha256": rust_pin["rust_lib_tree_sha256"],
            "rustlib_tree_sha256": rust_pin["rustlib_tree_sha256"],
        }
        if not isinstance(tool, dict) or any(
            tool.get(key) != value for key, value in expected_toolchain.items()
        ):
            fail("bridge staticlib receipt toolchain identity mismatch")
        output = run(
            str(emsdk / "upstream/bin/llvm-readobj"), "--file-headers", str(archive)
        )
        verify_wasm32_member_headers(output, "bridge staticlib")
        results["bridge_staticlib_sha256"] = sha256(archive)

    if args.host_shader_tool:
        tool = canonical(args.host_shader_tool, "host-shader-tool", directory=False)
        if not os.access(tool, os.X_OK):
            fail("host shader tool is not executable")
        receipt_path = args.host_shader_receipt
        if receipt_path:
            verify_host_shader_tool_receipt(
                Path(receipt_path),
                tool,
                source_pin["revision"],
                pins,
                sha256(SCRIPT_DIR / "build-host-shader-tool.sh"),
            )
            results["host_shader_sha256"] = sha256(tool)
        elif args.rust_staticlib:
            fail("--host-shader-receipt is required with build inputs")

    if args.receipt:
        output = receipt_output_path(args.receipt, cache)
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(
            json.dumps(results, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
    print(
        "RUNTIME_DEPENDENCIES_OK "
        f"assets={asset_count} archives={len(archives)} "
        f"emsdk={em['resolved_sdk_commit']} llvm={em['llvm_commit']} rust={rust_pin['toolchain']}"
    )


if __name__ == "__main__":
    main()
