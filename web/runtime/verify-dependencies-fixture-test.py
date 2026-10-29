#!/usr/bin/env python3
"""Exercise verifier rejection paths with deliberately fake temporary inputs."""

import hashlib
import importlib.util
import json
import os
import sys
import tempfile
from pathlib import Path

MODULE_PATH = Path(__file__).with_name("verify-dependencies.py")
PINS_PATH = Path(__file__).with_name("pins.json")
PINS = json.loads(PINS_PATH.read_text(encoding="utf-8"))
SPEC = importlib.util.spec_from_file_location("runtime_verifier", MODULE_PATH)
if not (SPEC and SPEC.loader):
    raise AssertionError("runtime verifier module spec or loader is missing")
verifier = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(verifier)


def rejected(action, expected: str) -> None:
    try:
        action()
    except SystemExit as exc:
        if expected not in str(exc):
            raise AssertionError((expected, exc))
    else:
        raise AssertionError(f"expected rejection containing {expected!r}")


def write_fake_emcc(
    path: Path,
    stdout: str,
    exit_code: int = 0,
    stderr: str = "cache sanity diagnostic\n",
) -> None:
    path.write_text(
        f"#!{sys.executable}\n"
        "import json, os, sys\n"
        "if os.environ.get('BLR_FIXTURE_EMCC_ENV'):\n"
        "    observed = {key: os.environ.get(key) for key in ('EM_CONFIG', 'EM_CACHE', 'EMCC_SKIP_SANITY_CHECK')}\n"
        "    open(os.environ['BLR_FIXTURE_EMCC_ENV'], 'w').write(json.dumps(observed))\n"
        "if os.environ.get('BLR_FIXTURE_EMCC_CACHE_WRITE'):\n"
        "    cache = os.environ.get('EM_CACHE')\n"
        "    if not cache or not os.path.isdir(cache):\n"
        "        sys.exit(97)\n"
        "    open(os.path.join(cache, 'fixture-write'), 'w').write('sanity cache write')\n"
        f"sys.stderr.write({stderr!r})\n"
        f"sys.stdout.write({stdout!r})\n"
        f"sys.exit({exit_code})\n",
        encoding="utf-8",
    )
    path.chmod(0o700)


with tempfile.TemporaryDirectory(prefix="blr-runtime-verifier-fixture-") as temporary:
    base = Path(temporary)

    closure_root = base / "closure-repo"
    for relative in (
        "Cargo.toml",
        "README.md",
        "crates/blr/Cargo.toml",
        "crates/blr/build.rs",
        "crates/blr_sys/Cargo.toml",
        "crates/blr_sys/build.rs",
        "crates/blr_sys/generated/blr.rs",
        "web/bridge/Cargo.toml",
        "web/bridge/Cargo.lock",
        "web/bridge/build.rs",
        "web/bridge/src/lib.rs",
    ):
        path = closure_root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"fixture: {relative}\n", encoding="utf-8")
    for relative in ("crates/blr/src", "crates/blr_sys/src"):
        path = closure_root / relative / "fixture.rs"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("// fixture source\n", encoding="utf-8")
    runtime_root = base / "runtime"
    runtime_root.mkdir()
    (runtime_root / "build-bridge-staticlib.sh").write_text(
        "#!/bin/sh\n", encoding="utf-8"
    )
    rust_root = base / "rust"
    rust_lock = rust_root / "lib/rustlib/src/rust/library/Cargo.lock"
    rust_lock.parent.mkdir(parents=True)
    rust_lock.write_text("fixture lock\n", encoding="utf-8")
    original_repo_root = verifier.REPO_ROOT
    original_script_dir = verifier.SCRIPT_DIR
    verifier.REPO_ROOT = closure_root
    verifier.SCRIPT_DIR = runtime_root
    original_closure = verifier.production_source_closure_sha256()
    receipt = {"inputs": verifier.bridge_staticlib_receipt_inputs(rust_root)}
    (closure_root / "web/bridge/build.rs").write_text(
        "// changed Cargo build input\n", encoding="utf-8"
    )
    if verifier.production_source_closure_sha256() == original_closure:
        raise AssertionError("production source closure ignored web/bridge/build.rs")
    rejected(
        lambda: verifier.verify_bridge_staticlib_receipt_inputs(receipt, rust_root),
        "bridge staticlib receipt source inputs mismatch",
    )
    verifier.REPO_ROOT = original_repo_root
    verifier.SCRIPT_DIR = original_script_dir

    # A tree's identity cannot depend on the order in which os.walk descends into siblings.
    traversal_trees = []
    for name, directory_order in (
        ("walk-forward", ("alpha", "zeta")),
        ("walk-reverse", ("zeta", "alpha")),
    ):
        tree = base / name
        for directory in directory_order:
            (tree / directory / "nested").mkdir(parents=True)
            (tree / directory / "nested" / "payload").write_bytes(
                f"same payload: {directory}\n".encode()
            )
        traversal_trees.append(tree)
    real_walk = os.walk

    def ordered_walk(root, *, followlinks=False, reverse=False):
        for current, dirs, files in real_walk(
            root, topdown=True, followlinks=followlinks
        ):
            dirs.sort(reverse=reverse)
            files.sort()
            yield current, dirs, files

    traversal_hashes = []
    try:
        for tree, reverse in zip(traversal_trees, (False, True)):
            verifier.os.walk = (
                lambda root, followlinks=False, reverse=reverse: ordered_walk(
                    root, followlinks=followlinks, reverse=reverse
                )
            )
            traversal_hashes.append(verifier.tree_sha256(tree))
    finally:
        verifier.os.walk = real_walk
    if traversal_hashes[0] != traversal_hashes[1]:
        raise AssertionError(
            "tree hash changed with valid os.walk sibling traversal order: "
            f"{traversal_hashes[0]} != {traversal_hashes[1]}"
        )
    print(f"TREE_TRAVERSAL_HASHES {traversal_hashes[0]} {traversal_hashes[1]}")

    expected_emcc = (
        "emcc (Emscripten gcc/clang-like replacement + linker emulating GNU ld) "
        + PINS["emscripten"]["emcc_version"]
    )
    fake_emcc = base / "emcc"
    selected_config = base / ".emscripten"
    selected_config.touch()
    observed_environment = base / "emcc-environment.json"
    inherited_cache = base / "inherited-em-cache"
    sdk_cache = base / "sdk-em-cache"
    inherited_cache.mkdir()
    sdk_cache.mkdir()
    previous_emcc_environment = {
        key: os.environ.get(key)
        for key in (
            "EM_CONFIG",
            "EM_CACHE",
            "EMCC_SKIP_SANITY_CHECK",
            "BLR_FIXTURE_EMCC_ENV",
            "BLR_FIXTURE_EMCC_CACHE_WRITE",
        )
    }
    write_fake_emcc(fake_emcc, expected_emcc + "\n")
    os.environ["BLR_FIXTURE_EMCC_ENV"] = str(observed_environment)
    os.environ["BLR_FIXTURE_EMCC_CACHE_WRITE"] = "1"
    os.environ["EM_CONFIG"] = str(base / "wrong-config")
    os.environ["EM_CACHE"] = str(inherited_cache)
    os.environ["EMCC_SKIP_SANITY_CHECK"] = "1"
    caller_emcc_environment = {
        key: os.environ.get(key) for key in previous_emcc_environment
    }
    verifier.require_emcc_version(
        fake_emcc, PINS["emscripten"]["emcc_version"], selected_config
    )
    observed = json.loads(observed_environment.read_text(encoding="utf-8"))
    if observed["EM_CONFIG"] != str(selected_config):
        raise AssertionError("emcc did not receive the selected EM_CONFIG")
    probe_cache = Path(observed["EM_CACHE"])
    if probe_cache in (inherited_cache, sdk_cache) or not probe_cache.is_absolute():
        raise AssertionError(f"emcc received a shared cache path: {probe_cache}")
    if observed["EMCC_SKIP_SANITY_CHECK"] is not None:
        raise AssertionError("emcc sanity checks were disabled for the version probe")
    if probe_cache.exists():
        raise AssertionError("temporary EM_CACHE survived a successful version probe")
    if list(inherited_cache.iterdir()) or list(sdk_cache.iterdir()):
        raise AssertionError("version probe wrote outside its temporary EM_CACHE")
    if any(
        os.environ.get(key) != value for key, value in caller_emcc_environment.items()
    ):
        raise AssertionError("version probe changed the caller environment")

    def assert_probe_cache_removed() -> None:
        observed_probe = json.loads(observed_environment.read_text(encoding="utf-8"))
        if Path(observed_probe["EM_CACHE"]).exists():
            raise AssertionError("temporary EM_CACHE survived a failed version probe")
        if list(inherited_cache.iterdir()) or list(sdk_cache.iterdir()):
            raise AssertionError(
                "failed version probe wrote outside its temporary EM_CACHE"
            )
        if any(
            os.environ.get(key) != value
            for key, value in caller_emcc_environment.items()
        ):
            raise AssertionError("failed version probe changed the caller environment")

    write_fake_emcc(fake_emcc, "emcc (wrong version)\n")
    rejected(
        lambda: verifier.require_emcc_version(
            fake_emcc, PINS["emscripten"]["emcc_version"], selected_config
        ),
        "Emscripten compiler version mismatch",
    )
    assert_probe_cache_removed()
    write_fake_emcc(fake_emcc, "")
    rejected(
        lambda: verifier.require_emcc_version(
            fake_emcc, PINS["emscripten"]["emcc_version"], selected_config
        ),
        "Emscripten compiler version mismatch",
    )
    assert_probe_cache_removed()
    write_fake_emcc(fake_emcc, expected_emcc + "\n", exit_code=7)
    rejected(
        lambda: verifier.require_emcc_version(
            fake_emcc, PINS["emscripten"]["emcc_version"], selected_config
        ),
        "command failed",
    )
    assert_probe_cache_removed()
    sdk_temp_parent = base / "sdk-temp-parent"
    sdk_temp_parent.mkdir()
    previous_tmpdir = os.environ.get("TMPDIR")
    previous_tempfile_dir = tempfile.tempdir
    os.environ["TMPDIR"] = str(sdk_temp_parent)
    tempfile.tempdir = None
    rejected(
        lambda: verifier.require_emcc_version(
            fake_emcc, PINS["emscripten"]["emcc_version"], selected_config
        ),
        "temporary Emscripten cache parent resolves inside pinned SDK",
    )
    if list(sdk_temp_parent.iterdir()):
        raise AssertionError(
            "version probe created a temporary cache inside pinned SDK"
        )
    if previous_tmpdir is None:
        os.environ.pop("TMPDIR", None)
    else:
        os.environ["TMPDIR"] = previous_tmpdir
    tempfile.tempdir = previous_tempfile_dir

    llvm_commit = PINS["emscripten"]["llvm_commit"]
    fake_llvm = base / "clang"
    write_fake_emcc(
        fake_llvm,
        f"clang version 20.1.8git ({llvm_commit})\n",
        stderr="warning: GCC installation path could not be detected\n",
    )
    verifier.require_llvm_tool_commit(fake_llvm, llvm_commit, "LLVM/clang")
    write_fake_emcc(fake_llvm, "clang version 20.1.8git (wrong commit)\n")
    rejected(
        lambda: verifier.require_llvm_tool_commit(fake_llvm, llvm_commit, "LLVM/clang"),
        f"expected {llvm_commit}",
    )
    write_fake_emcc(fake_llvm, "")
    rejected(
        lambda: verifier.require_llvm_tool_commit(fake_llvm, llvm_commit, "LLVM/clang"),
        "<empty stdout>",
    )
    write_fake_emcc(
        fake_llvm,
        "",
        stderr=f"warning: {llvm_commit}\n",
    )
    rejected(
        lambda: verifier.require_llvm_tool_commit(fake_llvm, llvm_commit, "LLVM/clang"),
        "<empty stdout>",
    )
    write_fake_emcc(
        fake_llvm, f"clang version 20.1.8git ({llvm_commit})\n", exit_code=9
    )
    rejected(
        lambda: verifier.require_llvm_tool_commit(fake_llvm, llvm_commit, "LLVM/clang"),
        "command failed",
    )
    for key, value in previous_emcc_environment.items():
        if value is None:
            os.environ.pop(key, None)
        else:
            os.environ[key] = value

    assets = base / "bundle" / "root"
    assets.mkdir(parents=True)
    payload = b"fixture only; not a Blender runtime"
    (assets / "fixture.dat").write_bytes(payload)
    digest = hashlib.sha256(payload).hexdigest()
    manifest = {
        "embed": "--embed-file root@/assets",
        "files": [{"path": "fixture.dat", "bytes": len(payload), "sha256": digest}],
    }
    manifest_path = assets.parent / "MANIFEST.json"
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    lock = base / "runtime-assets.lock.tsv"
    lock.write_text(
        f"path\tbytes\tsha256\nfixture.dat\t{len(payload)}\t{digest}\n",
        encoding="utf-8",
    )
    pins = {
        "runtime_assets": {
            "embed": "--embed-file root@/assets",
            "manifest_sha256": hashlib.sha256(manifest_path.read_bytes()).hexdigest(),
        }
    }

    _, count = verifier.verify_assets(assets, pins, lock)
    if count != 1:
        raise AssertionError(f"expected one verified runtime asset, got {count}")

    original_manifest = manifest_path.read_bytes()
    manifest_path.write_text(
        json.dumps({**manifest, "metadata": "changed"}), encoding="utf-8"
    )
    rejected(
        lambda: verifier.verify_assets(assets, pins, lock), "manifest SHA-256 mismatch"
    )
    manifest_path.write_bytes(original_manifest)

    (assets / "fixture.dat").write_bytes(b"tampered")
    rejected(lambda: verifier.verify_assets(assets, pins, lock), "content mismatch")
    (assets / "fixture.dat").write_bytes(payload)

    (assets / "extra.dat").write_bytes(b"unexpected")
    rejected(
        lambda: verifier.verify_assets(assets, pins, lock), "unexpected runtime asset"
    )
    (assets / "extra.dat").unlink()

    rejected(
        lambda: verifier.require_tree_pin("wrong", "pinned", "fake toolchain"),
        "fake toolchain",
    )
    wasm32 = "File: member-32.o\nFormat: WASM\nArch: wasm32\nAddressSize: 32bit\n"
    verifier.verify_wasm32_member_headers(wasm32, "fake wasm archive")
    mixed = (
        wasm32 + "\nFile: member-64.o\nFormat: WASM\nArch: wasm64\nAddressSize: 64bit\n"
    )
    rejected(
        lambda: verifier.verify_wasm32_member_headers(mixed, "fake mixed archive"),
        "non-wasm32 member",
    )
    fake_archive = base / "fake.a"
    fake_archive.write_bytes(b"not a wasm archive")
    receipt = base / "receipt.json"
    receipt.write_text(
        json.dumps(
            {
                "schema": "fake-receipt-v1",
                "archive": {"size": fake_archive.stat().st_size, "sha256": "0" * 64},
            }
        ),
        encoding="utf-8",
    )
    rejected(
        lambda: verifier.verify_receipt(receipt, "fake-receipt-v1", fake_archive, {}),
        "does not match",
    )

    rejected(
        lambda: verifier.canonical("relative/path", "fake input"), "must be absolute"
    )
    rejected(
        lambda: verifier.canonical(str(MODULE_PATH), "checkout input", directory=False),
        "outside the checkout",
    )
    rejected(
        lambda: verifier.canonical(
            str(assets / ".." / "root"), "aliased asset root", directory=True
        ),
        "must be passed as its canonical path",
    )
    cache = base / "private-cache"
    cache.mkdir()
    marker = cache / ".blr-runtime-cache-v1"
    marker.write_bytes(b"")
    verifier.verify_cache_marker(cache)
    marker.unlink()
    marker.symlink_to(manifest_path)
    rejected(
        lambda: verifier.verify_cache_marker(cache), "not marked as privately owned"
    )
    marker.unlink()
    marker.write_bytes(b"")
    if verifier.receipt_output_path(str(cache / "verification.json"), cache) != (
        cache / "verification.json"
    ):
        raise AssertionError("receipt output path did not preserve the in-cache path")
    rejected(
        lambda: verifier.receipt_output_path(str(base / "outside.json"), cache),
        "inside the private cache root",
    )
    rejected(
        lambda: verifier.receipt_output_path("relative-receipt.json", cache),
        "must be absolute",
    )
    # An installed SDK hashes the same whatever the installing umask was and whichever bytecode
    # caches `emcc` has written, but content, executability and world-writable entries count.
    sdk = base / "sdk"
    (sdk / "upstream").mkdir(parents=True)
    node_root = verifier.emsdk_node_root(sdk, PINS)
    node_root.mkdir(parents=True)
    (sdk / "upstream/fixture").write_text("emsdk\n", encoding="utf-8")
    (node_root / "bin/node").parent.mkdir(parents=True)
    (node_root / "bin/node").write_text("node\n", encoding="utf-8")
    (sdk / "tools").mkdir(parents=True)
    (sdk / "tools/shared.py").write_text("x = 1\n", encoding="utf-8")
    (sdk / "tools/clang").write_bytes(b"binary")
    (sdk / "tools/clang").chmod(0o755)
    (sdk / "tools").chmod(0o755)
    (sdk / "tools/shared.py").chmod(0o644)
    pristine = verifier.tree_sha256(sdk, distribution=True)
    foreign_sdk = base / "foreign-sdk"
    (foreign_sdk / "upstream").mkdir(parents=True)
    foreign_node_root = verifier.emsdk_node_root(foreign_sdk, PINS)
    foreign_node_root.mkdir(parents=True)
    (foreign_sdk / "upstream/fixture").write_text("foreign\n", encoding="utf-8")
    (foreign_node_root / "bin/node").parent.mkdir(parents=True)
    (foreign_node_root / "bin/node").write_text("foreign node\n", encoding="utf-8")
    observed_rust = base / "observed-rust"
    (observed_rust / "lib/rustlib/src/rust/library").mkdir(parents=True)
    (observed_rust / "lib/fixture").write_text("rust\n", encoding="utf-8")
    (observed_rust / "lib/rustlib/fixture").write_text("rustlib\n", encoding="utf-8")
    identity_receipt = {
        "toolchain": verifier.observed_bridge_toolchain(sdk, observed_rust, PINS)
    }
    verifier.verify_observed_bridge_toolchain(
        identity_receipt, sdk, observed_rust, PINS
    )
    rejected(
        lambda: verifier.verify_observed_bridge_toolchain(
            identity_receipt, foreign_sdk, observed_rust, PINS
        ),
        "bridge staticlib receipt emsdk path mismatch",
    )
    (sdk / "tools/__pycache__").mkdir()
    (sdk / "tools/__pycache__/shared.cpython-310.pyc").write_bytes(b"bytecode")
    (sdk / "tools/clang").chmod(0o700)
    (sdk / "tools/shared.py").chmod(0o600)
    (sdk / "tools").chmod(0o700)
    if verifier.tree_sha256(sdk, distribution=True) != pristine:
        raise AssertionError(
            "distribution tree hash changed for ignored cache and modes"
        )
    if verifier.tree_sha256(sdk) == pristine:
        raise AssertionError("regular tree hash ignored cache and mode differences")
    (sdk / "tools/clang").chmod(0o600)
    if verifier.tree_sha256(sdk, distribution=True) == pristine:
        raise AssertionError("distribution tree hash ignored an executable mode change")
    (sdk / "tools/clang").chmod(0o700)
    (sdk / "tools/shared.py").write_text("x = 2\n", encoding="utf-8")
    if verifier.tree_sha256(sdk, distribution=True) == pristine:
        raise AssertionError("distribution tree hash ignored a content change")
    (sdk / "tools/shared.py").chmod(0o646)
    rejected(lambda: verifier.tree_sha256(sdk, distribution=True), "world-writable")
    (sdk / "tools/shared.py").chmod(0o644)
    # The upstream pin excludes only the SDK cache's sanity marker, which names the install path
    # an unisolated `emcc` run saw; any other cache entry, or a non-file marker, still counts.
    upstream = sdk / "upstream"
    pristine_upstream = verifier.emsdk_upstream_tree_sha256(upstream)
    (upstream / "emscripten/cache").mkdir(parents=True)
    pristine_with_cache = verifier.emsdk_upstream_tree_sha256(upstream)
    (upstream / "emscripten/cache/sanity.txt").write_text(
        "6.0.13|/elsewhere/emsdk/upstream/bin", encoding="utf-8"
    )
    if verifier.emsdk_upstream_tree_sha256(upstream) != pristine_with_cache:
        raise AssertionError("upstream tree pin counted the SDK cache sanity marker")
    if verifier.tree_sha256(upstream, distribution=True) == pristine_with_cache:
        raise AssertionError(
            "distribution tree hash skipped a file outside the upstream pin"
        )
    (upstream / "emscripten/cache/other.txt").write_text("cache\n", encoding="utf-8")
    if verifier.emsdk_upstream_tree_sha256(upstream) == pristine_with_cache:
        raise AssertionError("upstream tree pin ignored another SDK cache file")
    (upstream / "emscripten/cache/other.txt").unlink()
    (upstream / "emscripten/cache/sanity.txt").unlink()
    (upstream / "emscripten/cache/sanity.txt").mkdir()
    if verifier.emsdk_upstream_tree_sha256(upstream) == pristine_with_cache:
        raise AssertionError(
            "upstream tree pin skipped a sanity marker that is not a file"
        )
    (upstream / "emscripten/cache/sanity.txt").rmdir()
    (upstream / "emscripten/cache").rmdir()
    (upstream / "emscripten").rmdir()
    if verifier.emsdk_upstream_tree_sha256(upstream) != pristine_upstream:
        raise AssertionError("upstream fixture did not restore its pristine pin")
    if (
        'HELPERS["emsdk_upstream_tree_sha256"](emsdk / "upstream")'
        not in MODULE_PATH.with_name("gui")
        .joinpath("verify-toolchain.py")
        .read_text(encoding="utf-8")
    ):
        raise AssertionError(
            "the GUI toolchain verifier must hash upstream with the same pin"
        )
    # The Rust toolchain pins exclude rustup's installation records: another install order,
    # component set or umask hashes the same, while every consumed file and any non-file entry
    # under a record's name still counts.
    toolchain = base / "toolchain"
    rustlib = toolchain / "lib/rustlib"
    (rustlib / "src/rust/library").mkdir(parents=True)
    (rustlib / "x86_64-unknown-linux-gnu/lib").mkdir(parents=True)
    (toolchain / "lib/librustc_driver.so").write_bytes(b"driver")
    (rustlib / "src/rust/library/Cargo.lock").write_text("lock\n", encoding="utf-8")
    (rustlib / "x86_64-unknown-linux-gnu/lib/libstd.rlib").write_bytes(b"std")
    (rustlib / "components").write_text("rustc\nrust-std\n", encoding="utf-8")
    (rustlib / "multirust-config.toml").write_text("rustc\n", encoding="utf-8")
    (rustlib / "manifest-rustc").write_text(
        "file:lib/librustc_driver.so\n", encoding="utf-8"
    )
    pristine_toolchain = verifier.rust_toolchain_tree_sha256(toolchain)
    (rustlib / "components").write_text("rust-std\nrustc\nclippy\n", encoding="utf-8")
    (rustlib / "multirust-config.toml").write_text("clippy\nrustc\n", encoding="utf-8")
    (rustlib / "manifest-clippy").write_text(
        "file:bin/clippy-driver\n", encoding="utf-8"
    )
    (rustlib / "multirust-channel-manifest.toml").write_text("date\n", encoding="utf-8")
    (rustlib / "rust-installer-version").write_text("3\n", encoding="utf-8")
    (rustlib / "src/rust/library/Cargo.lock").chmod(0o664)
    if verifier.rust_toolchain_tree_sha256(toolchain) != pristine_toolchain:
        raise AssertionError("Rust toolchain pins changed for rustup records or umask")
    for changed, restore in (
        (rustlib / "src/rust/library/Cargo.lock", "lock\n"),
        (rustlib / "x86_64-unknown-linux-gnu/lib/libstd.rlib", "std"),
    ):
        changed.write_text("edited\n", encoding="utf-8")
        edited = verifier.rust_toolchain_tree_sha256(toolchain)
        if edited[0] == pristine_toolchain[0] or edited[1] == pristine_toolchain[1]:
            raise AssertionError(
                f"Rust toolchain pins ignored a consumed file: {changed}"
            )
        changed.write_text(restore, encoding="utf-8")
    (toolchain / "lib/librustc_driver.so").write_bytes(b"edited")
    edited = verifier.rust_toolchain_tree_sha256(toolchain)
    if edited[0] == pristine_toolchain[0] or edited[1] != pristine_toolchain[1]:
        raise AssertionError("Rust compiler library pin ignored the compiler driver")
    (toolchain / "lib/librustc_driver.so").write_bytes(b"driver")
    (rustlib / "src/rust/manifest-planted").write_text("read\n", encoding="utf-8")
    if verifier.rust_toolchain_tree_sha256(toolchain) == pristine_toolchain:
        raise AssertionError("a nested manifest-* file was skipped as a rustup record")
    (rustlib / "src/rust/manifest-planted").unlink()
    (rustlib / "rust-installer-version").unlink()
    (rustlib / "rust-installer-version").mkdir()
    if verifier.rust_toolchain_tree_sha256(toolchain) == pristine_toolchain:
        raise AssertionError("a directory named like a rustup record was skipped")
    (rustlib / "rust-installer-version").rmdir()
    if verifier.rust_toolchain_tree_sha256(toolchain) != pristine_toolchain:
        raise AssertionError("Rust toolchain fixture did not restore its pristine pins")
    # The GUI toolchain verifier checks the same pins, so it must reuse this hash.
    gui_verifier = MODULE_PATH.with_name("gui").joinpath("verify-toolchain.py")
    gui_text = gui_verifier.read_text(encoding="utf-8")
    if (
        'HELPERS["rust_toolchain_tree_sha256"](rust_root)' not in gui_text
        or 'HELPERS["tree_sha256"](rust_root' in gui_text
    ):
        raise AssertionError(
            f"{gui_verifier} must hash Rust trees with rust_toolchain_tree_sha256"
        )
    # The skipped bytecode cache must not redirect the interpreter outside the hashed tree.
    outside = base / "planted-bytecode"
    outside.mkdir()
    (outside / "shared.cpython-310.pyc").write_bytes(b"planted")
    cache_dir = sdk / "tools/__pycache__"
    (cache_dir / "shared.cpython-310.pyc").unlink()
    (cache_dir / "shared.cpython-310.pyc").symlink_to(
        outside / "shared.cpython-310.pyc"
    )
    rejected(
        lambda: verifier.tree_sha256(sdk, distribution=True),
        "link, directory or special file",
    )
    (cache_dir / "shared.cpython-310.pyc").unlink()
    (cache_dir / "nested").mkdir()
    rejected(
        lambda: verifier.tree_sha256(sdk, distribution=True),
        "link, directory or special file",
    )
    (cache_dir / "nested").rmdir()
    (cache_dir / "loose.pyc").write_bytes(b"bytecode")
    (cache_dir / "loose.pyc").chmod(0o646)
    rejected(lambda: verifier.tree_sha256(sdk, distribution=True), "world-writable")
    (cache_dir / "loose.pyc").unlink()
    cache_dir.rmdir()
    cache_dir.symlink_to(outside)
    rejected(
        lambda: verifier.tree_sha256(sdk, distribution=True),
        "symlinked or non-directory",
    )
    cache_dir.unlink()
    if verifier.tree_sha256(sdk, distribution=True) == pristine:
        raise AssertionError("distribution tree hash ignored a skipped cache entry")

    # A sysroot whose installed metadata names its own absolute path hashes the same at any
    # location when relocated to its logical root, and only then.
    relocated = []
    for name in ("first-sysroot", "second sysroot"):
        tree = base / name
        (tree / "lib/pkgconfig").mkdir(parents=True)
        (tree / "lib/pkgconfig/zlib.pc").write_text(
            f"prefix={tree}\n", encoding="utf-8"
        )
        (tree / "lib/zlib.pc").symlink_to(tree / "lib/pkgconfig/zlib.pc")
        relocated.append(
            (
                verifier.tree_sha256(tree),
                verifier.tree_sha256(tree, logical_root="/assets"),
            )
        )
    if relocated[0][0] == relocated[1][0]:
        raise AssertionError(
            "absolute sysroot paths were not included in the regular hash"
        )
    if relocated[0][1] != relocated[1][1]:
        raise AssertionError("logical-root sysroot hashes differ after relocation")
    (base / "second sysroot/lib/pkgconfig/zlib.pc").write_text(
        "prefix=/assets/other\n", encoding="utf-8"
    )
    if (
        verifier.tree_sha256(base / "second sysroot", logical_root="/assets")
        == relocated[0][1]
    ):
        raise AssertionError(
            "logical-root sysroot hash ignored changed installed metadata"
        )

    checkout_alias = base / "checkout-alias"
    checkout_alias.symlink_to(verifier.REPO_ROOT, target_is_directory=True)
    rejected(
        lambda: verifier.canonical(
            str(checkout_alias / "README.md"), "symlink checkout input", directory=False
        ),
        "outside the checkout",
    )

print(
    "RUNTIME_VERIFIER_FAKE_FIXTURES_OK bridge_build_receipt tree_traversal llvm_stdout_identity tampered_asset manifest extra_asset wrong_toolchain mixed_archive receipt path_caps sdk_tree rust_toolchain_tree relocated_tree"
)
