#!/usr/bin/env python3
"""Package the current exact-5.2 GUI delta as a private, explicitly draft patch."""

import argparse
import ctypes
import errno
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

BASE = json.loads(
    (Path(__file__).resolve().parents[1] / "pins.json").read_text(encoding="utf-8")
)["blender"]["revision"]


def canonical(path: Path, label: str, *, strict: bool) -> Path:
    if not path.is_absolute():
        raise SystemExit(f"{label} must be an absolute path")
    current = Path(path.anchor)
    for part in path.parts[1:]:
        current /= part
        if current.is_symlink():
            raise SystemExit(f"{label} has a symlink path component: {current}")
    return path.resolve(strict=strict)


def disjoint(left: Path, left_name: str, right: Path, right_name: str) -> None:
    if left == right or left in right.parents or right in left.parents:
        raise SystemExit(f"{left_name} and {right_name} must be disjoint")


def publish_directory(staged: Path, output: Path) -> None:
    renameat2 = getattr(ctypes.CDLL(None, use_errno=True), "renameat2", None)
    if renameat2 is None:
        raise SystemExit("atomic no-overwrite directory publication is unavailable")
    renameat2.argtypes = [
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_int,
        ctypes.c_char_p,
        ctypes.c_uint,
    ]
    renameat2.restype = ctypes.c_int
    result = renameat2(-100, os.fsencode(staged), -100, os.fsencode(output), 1)
    if result != 0:
        code = ctypes.get_errno()
        if code == errno.EEXIST:
            raise SystemExit(f"output-dir appeared before publication: {output}")
        raise OSError(code, os.strerror(code), str(output))


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--candidate-source", type=Path, required=True)
    parser.add_argument("--assets-manifest", type=Path, required=True)
    parser.add_argument("--allowed-untracked-manifest", type=Path, required=True)
    parser.add_argument("--output-dir", type=Path, required=True)
    parser.add_argument(
        "--freeze-source",
        action="store_true",
        help="write a source-freeze receipt for the supplied reviewed inputs",
    )
    args = parser.parse_args()
    source = canonical(args.candidate_source, "candidate-source", strict=True)
    assets_manifest_path = canonical(
        args.assets_manifest, "assets-manifest", strict=True
    )
    allowed_path = canonical(args.allowed_untracked_manifest, "allowlist", strict=True)
    output = canonical(args.output_dir, "output-dir", strict=False)
    repo = Path(__file__).resolve().parents[3]
    if (
        source == repo
        or repo in source.parents
        or output == repo
        or repo in output.parents
        or allowed_path == repo
        or repo in allowed_path.parents
        or assets_manifest_path == repo
        or repo in assets_manifest_path.parents
    ):
        raise SystemExit(
            "candidate source, manifests, and draft outputs must stay outside the repository checkout"
        )
    disjoint(source, "candidate source", output, "draft output")
    for label, path in (
        ("assets manifest", assets_manifest_path),
        ("allowlist", allowed_path),
    ):
        disjoint(source, "candidate source", path, label)
        disjoint(output, "draft output", path, label)
    if output.exists():
        raise SystemExit("output-dir must be an absent absolute directory")
    if (
        subprocess.check_output(
            ["git", "-C", str(source), "rev-parse", "HEAD"], text=True
        ).strip()
        != BASE
    ):
        raise SystemExit("candidate source is not the pinned Blender base revision")
    status = subprocess.check_output(
        [
            "git",
            "-C",
            str(source),
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ]
    )
    if not status:
        raise SystemExit("candidate has no GUI source delta")
    records = status.split(b"\0")
    untracked = []
    index = 0
    while index < len(records) - 1:
        record = records[index]
        index += 1
        if len(record) < 4 or record[2:3] != b" ":
            raise SystemExit("unexpected Git status record")
        if record[:2] == b"??":
            untracked.append(record[3:].decode("utf-8", "strict"))
        elif b"R" in record[:2] or b"C" in record[:2]:
            index += 1
    allowlist = json.loads(allowed_path.read_text(encoding="utf-8"))
    if allowlist.get(
        "schema"
    ) != "blr-blender-gui-source-allowlist-v1" or not isinstance(
        allowlist.get("paths"), list
    ):
        raise SystemExit("untracked-source allowlist schema is invalid")
    allowed = allowlist["paths"]
    if any(
        not isinstance(path, str)
        or not path
        or Path(path).is_absolute()
        or ".." in Path(path).parts
        for path in allowed
    ):
        raise SystemExit("untracked-source allowlist contains an unsafe path")
    if allowed != sorted(set(allowed), key=lambda value: value.encode("utf-8")):
        raise SystemExit(
            "untracked-source allowlist paths must be unique and byte-sorted"
        )
    if sorted(untracked, key=lambda value: value.encode("utf-8")) != allowed:
        raise SystemExit(
            "candidate untracked files do not exactly match the reviewed allowlist"
        )
    assets = json.loads(assets_manifest_path.read_text(encoding="utf-8"))
    if (
        assets.get("schema") != "blr-blender-gui-assets-v1"
        or assets.get("blender_revision") != BASE
    ):
        raise SystemExit("GUI assets manifest does not match pinned Blender source")
    lfs_paths = {
        row["source_path"]
        for row in assets.get("added_files", [])
        if row.get("git_lfs_sha256")
    }
    changed_paths = subprocess.check_output(
        [
            "git",
            "-C",
            str(source),
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "HEAD",
            "--",
        ]
    ).split(b"\0")
    tracked = [
        path.decode("utf-8", "strict")
        for path in changed_paths
        if path and path.decode("utf-8", "strict") not in lfs_paths
    ]
    tracked_patch = subprocess.check_output(
        [
            "git",
            "-C",
            str(source),
            "diff",
            "--binary",
            "--no-renames",
            "HEAD",
            "--",
            *[f":(literal){path}" for path in tracked],
        ]
    )
    added_patches = []
    for relative in allowed:
        path = source / relative
        if path.is_symlink() or not path.is_file():
            raise SystemExit(
                f"allowed untracked source is not a regular file: {relative}"
            )
        result = subprocess.run(
            ["git", "diff", "--no-index", "--binary", "--", "/dev/null", relative],
            cwd=source,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        if result.returncode != 1:
            raise SystemExit(
                f"could not generate deterministic new-file patch for {relative}: {result.stderr.decode(errors='replace')}"
            )
        added_patches.append(result.stdout)
    patch = tracked_patch + b"".join(added_patches)
    if not patch:
        raise SystemExit(
            "candidate delta has no tracked patch; handle untracked source explicitly before packaging"
        )
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(
        prefix=f".{output.name}.stage-", dir=output.parent
    ) as temporary:
        staged = Path(temporary) / "output"
        staged.mkdir(mode=0o700)
        patch_path = staged / "blender-gui-draft.patch"
        patch_path.write_bytes(patch)
        inventory = staged / "source-content-inventory.json"
        subprocess.run(
            [
                "python3",
                str(Path(__file__).with_name("source-content-inventory.py")),
                "--source-dir",
                str(source),
                "--assets-manifest",
                str(assets_manifest_path),
                "--output",
                str(inventory),
            ],
            check=True,
        )
        packaged_allowlist = staged / "source-allowlist.json"
        shutil.copyfile(allowed_path, packaged_allowlist)
        packaged_assets = staged / "MANIFEST.gui.json"
        shutil.copyfile(assets_manifest_path, packaged_assets)
        receipt = {
            "schema": "blr-runtime-gui-source-draft-v1",
            "qualification": "draft; source freeze covers supplied inputs only; browser qualification is separate",
            "blender_base_revision": BASE,
            "patch_sha256": sha(patch_path),
            "patch_bytes": patch_path.stat().st_size,
            "allowlist_sha256": sha(allowed_path),
            "assets_manifest_sha256": sha(assets_manifest_path),
            "added_source_paths": allowed,
            "inventory_sha256": json.loads(inventory.read_text())["inventory_sha256"],
            "inventory": inventory.name,
            "patch": patch_path.name,
            "source_distribution": "private build delta and selected assets only; not a complete Blender source distribution",
        }
        draft_path = staged / "source-draft-receipt.json"
        draft_path.write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n")
        freeze_receipt = None
        if args.freeze_source:
            freeze_receipt = {
                "schema": "blr-runtime-gui-source-freeze-v1",
                "qualification": "source frozen for build verification; browser qualification separate",
                "blender_base_revision": BASE,
                "patch_sha256": receipt["patch_sha256"],
                "patch_bytes": receipt["patch_bytes"],
                "allowlist_sha256": receipt["allowlist_sha256"],
                "allowlist": packaged_allowlist.name,
                "assets_manifest_sha256": receipt["assets_manifest_sha256"],
                "assets_manifest": packaged_assets.name,
                "inventory_sha256": receipt["inventory_sha256"],
                "inventory": inventory.name,
                "draft_receipt_sha256": sha(draft_path),
                "draft_receipt": draft_path.name,
                "patch": patch_path.name,
                "source_distribution": receipt["source_distribution"],
            }
            (staged / "source-freeze-receipt.json").write_text(
                json.dumps(freeze_receipt, indent=2, sort_keys=True) + "\n"
            )
        publish_directory(staged, output)
    result = (
        "GUI_SOURCE_FREEZE_PACKAGE_OK" if args.freeze_source else "GUI_SOURCE_DRAFT_OK"
    )
    print(
        f"{result} patch_sha256={receipt['patch_sha256']} inventory_sha256={receipt['inventory_sha256']}"
    )


if __name__ == "__main__":
    main()
