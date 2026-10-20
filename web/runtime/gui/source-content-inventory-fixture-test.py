#!/usr/bin/env python3
"""Exercise source inventory identity across umasks, executable bits, and content."""

import json
import os
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

# A commit hook in a linked worktree exports an absolute GIT_DIR and GIT_INDEX_FILE; the
# fixture repositories below must never resolve to the caller's repository.
for _variable in subprocess.run(
    ["git", "rev-parse", "--local-env-vars"], check=True, capture_output=True, text=True
).stdout.split():
    os.environ.pop(_variable, None)

# Fixture Git must not inherit caller or system configuration (hooks, signing, templates, etc.).
os.environ["GIT_CONFIG_GLOBAL"] = os.devnull
os.environ["GIT_CONFIG_NOSYSTEM"] = "1"
os.environ["GIT_AUTHOR_NAME"] = "Inventory Fixture"
os.environ["GIT_AUTHOR_EMAIL"] = "inventory@example.invalid"
os.environ["GIT_COMMITTER_NAME"] = "Inventory Fixture"
os.environ["GIT_COMMITTER_EMAIL"] = "inventory@example.invalid"

SCRIPT = Path(__file__).with_name("source-content-inventory.py")


def run(command, *, cwd=None):
    return subprocess.run(command, cwd=cwd, check=True, text=True, capture_output=True)


def inventory(source: Path, manifest: Path, output: Path) -> dict:
    result = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--source-dir",
            str(source),
            "--assets-manifest",
            str(manifest),
            "--output",
            str(output),
        ],
        check=False,
        text=True,
        capture_output=True,
    )
    if result.returncode != 0 or "GUI_SOURCE_INVENTORY_OK" not in result.stderr:
        raise SystemExit(f"source inventory failed: {result.stderr}")
    return json.loads(output.read_text(encoding="utf-8"))


def main() -> None:
    with tempfile.TemporaryDirectory(prefix="blr-gui-inventory-fixture-") as temporary:
        root = Path(temporary)
        seed = root / "seed"
        seed.mkdir()
        run(["git", "init", "--quiet", str(seed)])
        run(["git", "-C", str(seed), "config", "user.name", "Inventory Fixture"])
        run(
            [
                "git",
                "-C",
                str(seed),
                "config",
                "user.email",
                "inventory@example.invalid",
            ]
        )
        (seed / "source.cc").write_bytes(b"base\n")
        run(["git", "-C", str(seed), "add", "source.cc"])
        run(["git", "-C", str(seed), "commit", "--quiet", "-m", "base"])
        revision = run(["git", "-C", str(seed), "rev-parse", "HEAD"]).stdout.strip()
        candidate, replay = root / "candidate", root / "replay"
        run(["git", "clone", "--quiet", str(seed), str(candidate)])
        run(["git", "clone", "--quiet", str(seed), str(replay)])

        manifest = root / "assets.json"
        manifest.write_text(
            json.dumps(
                {
                    "schema": "blr-blender-gui-assets-v1",
                    "blender_revision": revision,
                    "added_files": [],
                }
            ),
            encoding="utf-8",
        )
        (candidate / "source.cc").unlink()
        previous_umask = os.umask(0o002)
        try:
            (candidate / "source.cc").write_bytes(b"changed\n")
        finally:
            os.umask(previous_umask)
        (replay / "source.cc").unlink()
        previous_umask = os.umask(0o077)
        try:
            (replay / "source.cc").write_bytes(b"changed\n")
        finally:
            os.umask(previous_umask)
        candidate_mode = stat.S_IMODE((candidate / "source.cc").stat().st_mode)
        replay_mode = stat.S_IMODE((replay / "source.cc").stat().st_mode)
        if (candidate_mode, replay_mode) != (0o664, 0o600):
            raise SystemExit(
                f"fixture did not produce the umask case: {candidate_mode:o}, {replay_mode:o}"
            )

        candidate_inventory = inventory(
            candidate, manifest, root / "candidate-inventory.json"
        )
        replay_inventory = inventory(replay, manifest, root / "replay-inventory.json")
        if (
            candidate_inventory["inventory_sha256"]
            != replay_inventory["inventory_sha256"]
        ):
            raise SystemExit(
                "umask-only permission differences changed source inventory identity"
            )
        if (
            candidate_inventory["files"][0]["mode"] != 0o644
            or replay_inventory["files"][0]["mode"] != 0o644
        ):
            raise SystemExit("regular files did not normalize to Git mode 0644")
        normalized_hash = candidate_inventory["inventory_sha256"]

        replay_path = replay / "source.cc"
        replay_path.chmod(0o755)
        executable_inventory = inventory(
            replay, manifest, root / "executable-inventory.json"
        )
        if (
            executable_inventory["inventory_sha256"] == normalized_hash
            or executable_inventory["files"][0]["mode"] != 0o755
        ):
            raise SystemExit(
                "owner executable-bit change did not alter source inventory"
            )

        replay_path.write_bytes(b"different\n")
        content_inventory = inventory(replay, manifest, root / "content-inventory.json")
        if (
            content_inventory["inventory_sha256"]
            == executable_inventory["inventory_sha256"]
        ):
            raise SystemExit("content change did not alter source inventory")
    print(
        f"GUI_SOURCE_INVENTORY_FIXTURES_OK umask_equal=1 executable_change=1 content_change=1 sha256={normalized_hash}"
    )


if __name__ == "__main__":
    main()
