#!/usr/bin/env python3
"""Exercise the runtime asset stager with deliberately fake temporary inputs."""

import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

SCRIPT = Path(__file__).with_name("stage-runtime-assets.py")
EMBED = "--embed-file root@/assets"


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def write(path: Path, data: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)


def stage(
    base: Path, output: Path, pins: Path, lock: Path
) -> subprocess.CompletedProcess:
    return subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--blender-source",
            str(base / "blender"),
            "--sysroot",
            str(base / "sysroot"),
            "--output",
            str(output),
            "--pins",
            str(pins),
            "--lock",
            str(lock),
        ],
        capture_output=True,
        text=True,
        check=False,
    )


def rejected(result: subprocess.CompletedProcess, expected: str, output: Path) -> None:
    if result.returncode == 0:
        raise AssertionError(result)
    if expected not in result.stderr:
        raise AssertionError((expected, result.stderr))
    if output.exists():
        raise AssertionError(output)
    if list(output.parent.glob(f".{output.name}.staging-*")):
        raise AssertionError("staging left behind")


def tree(path: Path) -> dict[str, bytes]:
    return {
        item.relative_to(path).as_posix(): item.read_bytes()
        for item in sorted(path.rglob("*"))
        if item.is_file()
    }


def rejected_existing(
    result: subprocess.CompletedProcess, expected: str, output: Path, before: dict
) -> None:
    if result.returncode == 0:
        raise AssertionError(result)
    if expected not in result.stderr:
        raise AssertionError((expected, result.stderr))
    if tree(output) != before:
        raise AssertionError("existing output changed")
    if list(output.parent.glob(f".{output.name}.staging-*")):
        raise AssertionError("staging left behind")


def main() -> None:
    production_lock = SCRIPT.with_name("runtime-assets.lock.tsv").read_text(
        encoding="utf-8"
    )
    for startup_module in (
        "5.3/scripts/startup/bl_ui/properties_compositor.py",
        "5.3/scripts/startup/bl_ui/space_project.py",
    ):
        if not any(
            line.startswith(f"{startup_module}\t")
            for line in production_lock.splitlines()[1:]
        ):
            raise AssertionError(
                f"required Blender startup module is not locked: {startup_module}"
            )

    with tempfile.TemporaryDirectory(prefix="blr-runtime-assets-fixture-") as raw:
        base = Path(raw).resolve()
        sources = {
            "5.3/COPYING": ("blender/COPYING", b"copying\n"),
            "5.3/datafiles/colormanagement/config.ocio": (
                "blender/release/datafiles/colormanagement/config.ocio",
                b"ocio\n",
            ),
            "5.3/scripts/startup/bl_ui/__init__.py": (
                "blender/scripts/startup/bl_ui/__init__.py",
                b"# ui\n",
            ),
            "5.3/scripts/startup/bl_ui/properties_compositor.py": (
                "blender/scripts/startup/bl_ui/properties_compositor.py",
                b"# compositor UI\n",
            ),
            "5.3/scripts/startup/bl_ui/space_project.py": (
                "blender/scripts/startup/bl_ui/space_project.py",
                b"# project space UI\n",
            ),
            "lib/python3.13/os.py": ("sysroot/lib/python3.13/os.py", b"# os\n"),
        }
        for _, (relative, data) in sources.items():
            write(base / relative, data)
        # Files outside the lock are never staged.
        write(base / "blender/scripts/startup/unlisted.py", b"# unlisted\n")
        write(base / "sysroot/lib/libpython3.13.a", b"archive")

        lock = base / "runtime-assets.lock.tsv"
        rows = sorted(
            (name, len(data), digest(data)) for name, (_, data) in sources.items()
        )
        lock.write_text(
            "path\tbytes\tsha256\n"
            + "".join(f"{name}\t{size}\t{sha}\n" for name, size, sha in reversed(rows)),
            encoding="utf-8",
        )
        manifest = (
            json.dumps(
                {
                    "embed": EMBED,
                    "files": [
                        {"path": name, "bytes": size, "sha256": sha}
                        for name, size, sha in rows
                    ],
                },
                indent=2,
            )
            + "\n"
        ).encode()
        pins = base / "pins.json"
        pin_values = {
            "embed": EMBED,
            "manifest_sha256": digest(manifest),
            "lock_sha256": digest(lock.read_bytes()),
        }
        pins.write_text(json.dumps({"runtime_assets": pin_values}), encoding="utf-8")

        output = base / "out" / "assets"
        output.parent.mkdir()
        result = stage(base, output, pins, lock)
        if result.returncode != 0:
            raise AssertionError(result)
        expected_success = (
            f"RUNTIME_ASSETS_OK files={len(rows)} manifest_sha256={digest(manifest)}"
        )
        if expected_success not in result.stdout:
            raise AssertionError
        if (output / "MANIFEST.json").read_bytes() != manifest:
            raise AssertionError
        staged = sorted(
            path.relative_to(output / "root").as_posix()
            for path in (output / "root").rglob("*")
            if path.is_file()
        )
        if staged != [name for name, _, _ in rows]:
            raise AssertionError(staged)
        for name, (relative, data) in sources.items():
            if (output / "root" / name).read_bytes() != data:
                raise AssertionError(name)

        published = tree(output)
        rejected_existing(
            stage(base, output, pins, lock), "absent absolute path", output, published
        )

        again = base / "out" / "again"
        wrong_pins = base / "wrong-pins.json"
        wrong_pins.write_text(
            json.dumps({"runtime_assets": {**pin_values, "manifest_sha256": "0" * 64}}),
            encoding="utf-8",
        )
        rejected(
            stage(base, again, wrong_pins, lock),
            f"produced {digest(manifest)}, pinned {'0' * 64}",
            again,
        )

        stale_lock_pins = base / "stale-lock-pins.json"
        stale_lock_pins.write_text(
            json.dumps({"runtime_assets": {**pin_values, "lock_sha256": "1" * 64}}),
            encoding="utf-8",
        )
        rejected(
            stage(base, again, stale_lock_pins, lock),
            "lock SHA-256 differs from pins.json",
            again,
        )

        write(base / "sysroot/lib/python3.13/os.py", b"# changed\n")
        rejected(
            stage(base, again, pins, lock),
            "differs from the lock: lib/python3.13/os.py",
            again,
        )
        write(base / "sysroot/lib/python3.13/os.py", b"# os\n")

        pointer = base / "blender/release/datafiles/colormanagement/config.ocio"
        pointer.write_bytes(
            b"version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 5\n"
        )
        rejected(stage(base, again, pins, lock), "unhydrated Git LFS pointer", again)
        pointer.write_bytes(b"ocio\n")

        (base / "blender/COPYING").unlink()
        rejected(stage(base, again, pins, lock), "missing or not a regular file", again)
        write(base / "blender/COPYING", b"copying\n")

        unmapped = base / "unmapped.tsv"
        unmapped.write_text(
            lock.read_text(encoding="utf-8") + f"5.2/COPYING\t1\t{digest(b'x')}\n",
            encoding="utf-8",
        )
        unmapped_pins = base / "unmapped-pins.json"
        unmapped_rows = sorted([*rows, ("5.2/COPYING", 1, digest(b"x"))])
        unmapped_manifest = (
            json.dumps(
                {
                    "embed": EMBED,
                    "files": [
                        {"path": name, "bytes": size, "sha256": sha}
                        for name, size, sha in unmapped_rows
                    ],
                },
                indent=2,
            )
            + "\n"
        ).encode()
        unmapped_pins.write_text(
            json.dumps(
                {
                    "runtime_assets": {
                        "embed": EMBED,
                        "manifest_sha256": digest(unmapped_manifest),
                        "lock_sha256": digest(unmapped.read_bytes()),
                    }
                }
            ),
            encoding="utf-8",
        )
        rejected(
            stage(base, again, unmapped_pins, unmapped),
            "no mapped source: 5.2/COPYING",
            again,
        )

        result = stage(base, again, pins, lock)
        if result.returncode != 0:
            raise AssertionError(result)
    print("runtime asset stager fixture: PASS")


if __name__ == "__main__":
    main()
