#!/usr/bin/env python3
"""Adversarial, daemon-free fixtures for local image distribution bundles."""

from __future__ import annotations

import hashlib
import importlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tempfile
import textwrap
import threading
import time
import unittest
from pathlib import Path
from typing import Any
from unittest.mock import patch

# A commit hook in a linked worktree exports an absolute GIT_DIR and GIT_INDEX_FILE; the
# fixture repositories below must never resolve to the caller's repository.
for _variable in subprocess.run(
    ["git", "rev-parse", "--local-env-vars"], check=True, capture_output=True, text=True
).stdout.split():
    os.environ.pop(_variable, None)


def _fixture_git(*args: str) -> None:
    """Run fixture-owned Git without the caller's global or system configuration.

    A runner's signing, hook or init-template settings would otherwise decide whether the
    throwaway repositories can be created at all.
    """
    environment = {
        **os.environ,
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_NOSYSTEM": "1",
    }
    subprocess.run(["git", *args], check=True, env=environment)


sys.path.insert(0, str(Path(__file__).resolve().parent))
image_distribution = importlib.import_module("image_distribution")

try:
    import resource
except ImportError:
    resource = None

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts/image_distribution.py"
ALLOWLIST = (
    "Dockerfile",
    ".docker/Dockerfile.wheel",
    ".dockerignore",
    "Cargo.toml",
    "Cargo.lock",
    "LICENSE-MIT",
    "LICENSE-APACHE",
    "scripts/bpy_wheel_requirements.txt",
    "scripts/image_inventory.py",
    "scripts/image_distribution.py",
)
TAG = "v0.2.0"


def sha(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def tar_bytes(entries: list[tuple[str, bytes | None, bytes | None]]) -> bytes:
    """Build regular/symlink tar members; None payload means a directory."""
    output = io.BytesIO()
    with tarfile.open(fileobj=output, mode="w") as archive:
        for name, payload, linkname in entries:
            info = tarfile.TarInfo(name)
            info.mtime = 0
            if linkname is not None:
                info.type = tarfile.SYMTYPE
                info.linkname = linkname
                archive.addfile(info)
            elif payload is None:
                info.type = tarfile.DIRTYPE
                archive.addfile(info)
            else:
                info.size = len(payload)
                archive.addfile(info, io.BytesIO(payload))
    return output.getvalue()


class ZeroReader:
    def __init__(self, size: int) -> None:
        self.remaining = size

    def read(self, size: int = -1) -> bytes:
        if self.remaining <= 0:
            return b""
        count = min(self.remaining, 1024 * 1024 if size < 0 else size)
        self.remaining -= count
        return bytes(count)


def process_has_exited(pid: int, timeout: float = 5.0) -> bool:
    """Wait until `pid` has exited, counting an unreaped zombie as exited.

    A killed descendant whose parent also exited is reparented and reaped asynchronously, and a
    runner whose reaper is slow or absent can keep it a zombie, which `kill(pid, 0)` still finds.
    Without procfs the zombie state is unreadable, so only reaping counts as exit there.
    """
    procfs = Path("/proc/self/stat").is_file()
    deadline = time.monotonic() + timeout
    while True:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return True
        if procfs:
            try:
                stat = Path(f"/proc/{pid}/stat").read_text(
                    encoding="ascii", errors="replace"
                )
            except (FileNotFoundError, ProcessLookupError):
                return True
            # The state field follows the parenthesised command name, which may contain ")".
            if stat.rpartition(")")[2].split()[0] == "Z":
                return True
        if time.monotonic() >= deadline:
            return False
        time.sleep(0.05)


def write_large_inventory(path: Path, kind: str, image_id: str) -> None:
    payload_size = 80 * 1024 * 1024
    digest = hashlib.sha256()
    chunk = bytes(1024 * 1024)
    for _ in range(payload_size // len(chunk)):
        digest.update(chunk)
    files = {
        "workspace/Cargo.toml": b'[workspace]\nresolver = "2"\n',
        "workspace/Cargo.lock": b"version = 4\n",
        "workspace/crates/blr/src/lib.rs": b"pub fn fixture() {}\n",
        "notices/LICENSE-MIT": b"MIT license fixture\n",
    }
    records = [
        {
            "path": name,
            "sha256": sha(data),
            "bytes": len(data),
            "category": "notice" if name.startswith("notices/") else "source",
            "origin": "fixture image inventory",
        }
        for name, data in files.items()
    ]
    records.append(
        {
            "path": "workspace/large.bin",
            "sha256": digest.hexdigest(),
            "bytes": payload_size,
            "category": "source",
            "origin": "generated resource-bound fixture",
        }
    )
    doc = {
        "format": "blr-image-inventory-v1",
        "image_id": image_id,
        "kind": kind,
        "runtime": {
            "blender": [5, 3, 0],
            "blender_version": "5.3.0",
            "blender_build_hash": "02f0899d78e3",
            "python": "3.13.13" if kind == "source" else "3.13.18",
            "python_executable": "/opt/blr-python/bin/python",
            "uid": 1000,
            "platform": "Linux x86_64",
        },
        "files": records,
        "missing_materials": [],
    }
    encoded = json.dumps(doc, sort_keys=True, separators=(",", ":")).encode() + b"\n"
    with tarfile.open(path, "w") as archive:
        for name, data in [("inventory.json", encoded), *files.items()]:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))
        info = tarfile.TarInfo("workspace/large.bin")
        info.size = payload_size
        archive.addfile(info, ZeroReader(payload_size))


def inventory_fixture(kind: str, image_id: str) -> bytes:
    files = {
        "workspace/Cargo.toml": b'[workspace]\nresolver = "2"\n',
        "workspace/Cargo.lock": b"version = 4\n",
        "workspace/crates/blr/src/lib.rs": b"pub fn fixture() {}\n",
        "notices/LICENSE-MIT": b"MIT license fixture\n",
    }
    records = [
        {
            "path": path,
            "sha256": sha(data),
            "bytes": len(data),
            "category": "notice" if path.startswith("notices/") else "source",
            "origin": "fixture image inventory",
        }
        for path, data in files.items()
    ]
    doc = {
        "format": "blr-image-inventory-v1",
        "image_id": image_id,
        "kind": kind,
        "runtime": {
            "blender": [5, 3, 0],
            "blender_version": "5.3.0",
            "blender_build_hash": "02f0899d78e3",
            "python": "3.13.13" if kind == "source" else "3.13.18",
            "python_executable": "/opt/blr-python/bin/python",
            "uid": 1000,
            "platform": "Linux x86_64",
        },
        "dpkg_packages": [],
        "python_distributions": [],
        "files": records,
        "missing_materials": ["fixture records unavailable corresponding source"],
        "notice_scan": {"method": "fixture", "roots": [], "complete": False},
    }
    encoded = json.dumps(doc, sort_keys=True, separators=(",", ":")).encode() + b"\n"
    return tar_bytes(
        [
            ("inventory.json", encoded, None),
            *[(name, data, None) for name, data in files.items()],
        ]
    )


def image_layer() -> bytes:
    return tar_bytes([("layer.txt", b"small image layer\n", None)])


def image_layer_name() -> str:
    return f"blobs/sha256/{sha(image_layer())}"


def image_config_name(image_id: str) -> str:
    return f"blobs/sha256/{image_id.removeprefix('sha256:')}"


def image_fixture() -> tuple[str, bytes]:
    layer = image_layer()
    layer_digest = sha(layer)
    layer_name = image_layer_name()
    config = {
        "architecture": "amd64",
        "os": "linux",
        "config": {"User": "1000:1000"},
        "rootfs": {"type": "layers", "diff_ids": ["sha256:" + layer_digest]},
    }
    config_bytes = json.dumps(config, sort_keys=True, separators=(",", ":")).encode()
    image_id = "sha256:" + sha(config_bytes)
    config_name = image_config_name(image_id)
    oci_manifest = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {
            "mediaType": "application/vnd.oci.image.config.v1+json",
            "digest": image_id,
            "size": len(config_bytes),
        },
        "layers": [
            {
                "mediaType": "application/vnd.oci.image.layer.v1.tar",
                "digest": "sha256:" + layer_digest,
                "size": len(layer),
            }
        ],
    }
    oci_manifest_bytes = json.dumps(
        oci_manifest, sort_keys=True, separators=(",", ":")
    ).encode()
    oci_manifest_digest = sha(oci_manifest_bytes)
    oci_manifest_name = f"blobs/sha256/{oci_manifest_digest}"
    index = {
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.index.v1+json",
        "manifests": [
            {
                "mediaType": "application/vnd.oci.image.manifest.v1+json",
                "digest": "sha256:" + oci_manifest_digest,
                "size": len(oci_manifest_bytes),
            }
        ],
    }
    history_minimal = {
        "id": "a" * 64,
        "parent": "b" * 64,
        "created": "2026-10-11T00:00:00Z",
        "container_config": {"Cmd": ["/bin/sh", "-c", "fixture layer"]},
        "os": "linux",
    }
    history_full = {
        **history_minimal,
        "architecture": "amd64",
        "config": {"User": "1000:1000"},
    }
    history_records = []
    for record in (history_minimal, history_full):
        payload = json.dumps(record, sort_keys=True, separators=(",", ":")).encode()
        history_records.append((f"blobs/sha256/{sha(payload)}", payload, None))
    manifest = [
        {
            "Config": config_name,
            "RepoTags": None,
            "Layers": [layer_name],
            "LayerSources": {
                "sha256:"
                + layer_digest: {
                    "mediaType": "application/vnd.oci.image.layer.v1.tar",
                    "size": len(layer),
                    "digest": "sha256:" + layer_digest,
                }
            },
        }
    ]
    archive = tar_bytes(
        [
            ("oci-layout", b'{"imageLayoutVersion":"1.0.0"}', None),
            ("index.json", json.dumps(index, separators=(",", ":")).encode(), None),
            (oci_manifest_name, oci_manifest_bytes, None),
            (
                "manifest.json",
                json.dumps(manifest, separators=(",", ":")).encode(),
                None,
            ),
            (config_name, config_bytes, None),
            (layer_name, layer, None),
            *history_records,
        ]
    )
    return image_id, archive


FAKE_DOCKER = textwrap.dedent("""\
    #!/usr/bin/env python3
    import json, os, shutil, sys, time
    from pathlib import Path
    root = Path(os.environ['FAKE_DOCKER_ROOT'])
    state_path = root / 'state.json'
    state = json.loads(state_path.read_text())
    args = sys.argv[1:]
    with (root / 'calls.jsonl').open('a') as stream:
        stream.write(json.dumps(args) + '\\n')
    def fail(name):
        spec = state.get('fail', {}).get(name)
        if spec:
            print(spec.get('message', 'injected ' + name + ' failure'), file=sys.stderr)
            raise SystemExit(spec.get('exit', 19))
    cidfile = args[args.index('--cidfile') + 1] if '--cidfile' in args else None
    container_id = 'a' * 64
    if args and args[0] == 'run' and cidfile:
        Path(cidfile).write_text(container_id)
        state['container_present'] = True
        state_path.write_text(json.dumps(state))
    if args[:2] == ['rm', '--force']:
        if state.get('rm_fail'):
            print('injected rm failure', file=sys.stderr)
            raise SystemExit(19)
        if args != ['rm', '--force', container_id]:
            print('unexpected docker rm ID', file=sys.stderr)
            raise SystemExit(125)
        state['container_present'] = False
        state_path.write_text(json.dumps(state))
    if args[:2] == ['ps', '--all']:
        if state.get('ps_fail'):
            print('injected daemon query failure', file=sys.stderr)
            raise SystemExit(19)
        if state.get('container_present'):
            print(container_id)
    if args[:2] in (['rm', '--force'], ['ps', '--all']):
        pass
    elif args and args[0] == 'inspect':
        if args != ['inspect', '--type', 'image', state['requested_image']]:
            print('unsupported Docker inspect argv: ' + json.dumps(args), file=sys.stderr)
            raise SystemExit(125)
        fail('inspect')
        row = {'Id': state['inspect_id'], 'Os': state['os'], 'Architecture': state['architecture'],
               'Config': {'User': state['user']}}
        inspect_output = json.dumps([row]).encode() + b'\\n'
        sys.stdout.buffer.write(inspect_output)
        sys.stdout.buffer.write(b' ' * state.get('inspect_padding', 0))
    elif args[:3] == ['image', 'save', '-o']:
        fail('save')
        if not state.get('save_no_output'):
            shutil.copyfile(root / 'image.tar', args[3])
    elif args[:3] == ['image', 'load', '-i']:
        fail('load')
        print('Loaded image ID: ' + state.get('loaded_id', state['inspect_id']))
    elif args and args[0] == 'run' and '-i' in args:
        fail('inventory')
        (root / 'inventory.started').write_text('ready\\n')
        if state.get('hang_inventory'):
            time.sleep(30)
        sys.stdout.buffer.write((root / 'inventory.tar').read_bytes())
        state['container_present'] = False
        state_path.write_text(json.dumps(state))
    elif args and args[0] == 'run' and any('doctor' in arg for arg in args):
        fail('doctor')
        if state.get('hang_doctor'):
            time.sleep(30)
        print(state.get('doctor_output', 'bpy.version="5.3.0"\\npython.version="3.13.13 (fixture)"\\nstatus=healthy'))
        state['container_present'] = False
        state_path.write_text(json.dumps(state))
    else:
        print('unexpected fake docker argv: ' + json.dumps(args), file=sys.stderr)
        raise SystemExit(97)
    """)


class ProcessHasExitedFixtures(unittest.TestCase):
    """A live pid whose procfs entry vanishes mid-poll has exited, whichever way it vanishes."""

    @unittest.skipUnless(Path("/proc/self/stat").is_file(), "needs procfs")
    def test_procfs_entry_vanishing_during_the_poll_counts_as_exit(self) -> None:
        # Exit after open fails the read with ESRCH; exit before open fails it with ENOENT.
        for vanished in (
            ProcessLookupError(3, "ESRCH"),
            FileNotFoundError(2, "ENOENT"),
        ):
            with self.subTest(vanished=type(vanished).__name__):
                with patch.object(Path, "read_text", side_effect=vanished):
                    self.assertTrue(process_has_exited(os.getpid(), timeout=0))


class ImageDistributionFixtures(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory(
            prefix="blr-image-distribution-fixture-"
        )
        self.base = Path(self.temp.name)
        self.fake_root = self.base / "fake-docker"
        self.fake_root.mkdir()
        self.bin = self.base / "bin"
        self.bin.mkdir()
        docker = self.bin / "docker"
        docker.write_text(FAKE_DOCKER, encoding="utf-8")
        docker.chmod(0o755)
        self.image_id, image_archive = image_fixture()
        (self.fake_root / "image.tar").write_bytes(image_archive)
        (self.fake_root / "inventory.tar").write_bytes(
            inventory_fixture("source", self.image_id)
        )
        self.state: dict[str, Any] = {
            "inspect_id": self.image_id,
            "requested_image": self.image_id,
            "os": "linux",
            "architecture": "amd64",
            "user": "1000:1000",
        }
        self.write_state()
        self.source = self.base / "source"
        self.materials = self.base / "materials"
        self.bundle_index = 0
        self.source.mkdir()
        self.materials.mkdir()
        self.write_source()
        (self.materials / "UPSTREAM-NOTICE.txt").write_text(
            "review material\n", encoding="utf-8"
        )
        self.init_git()
        self.output = self.base / "bundle"

    def tearDown(self) -> None:
        self.temp.cleanup()

    def write_state(self) -> None:
        (self.fake_root / "state.json").write_text(
            json.dumps(self.state), encoding="utf-8"
        )

    def write_source(self) -> None:
        for relative in ALLOWLIST:
            path = self.source / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            real = ROOT / relative
            if real.is_file():
                shutil.copyfile(real, path)
            else:
                path.write_text(f"fixture input {relative}\n", encoding="utf-8")

    def init_git(self) -> None:
        _fixture_git("init", "-q", str(self.source))
        _fixture_git("-C", str(self.source), "config", "user.name", "Fixture")
        _fixture_git(
            "-C", str(self.source), "config", "user.email", "fixture@example.invalid"
        )
        _fixture_git("-C", str(self.source), "add", ".")
        _fixture_git("-C", str(self.source), "commit", "-qm", "fixture source")

    def env(self) -> dict[str, str]:
        return {
            **os.environ,
            "PATH": f"{self.bin}{os.pathsep}{os.environ.get('PATH', '')}",
            "FAKE_DOCKER_ROOT": str(self.fake_root),
        }

    def cli(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [sys.executable, str(SCRIPT), *args],
            cwd=ROOT,
            env=self.env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
        )

    def prepare(
        self,
        kind: str = "source",
        output: Path | None = None,
        release_tag: str = TAG,
        timeout: float | None = None,
    ) -> subprocess.CompletedProcess[str]:
        self.write_state()
        if kind != "source":
            (self.fake_root / "inventory.tar").write_bytes(
                inventory_fixture(kind, self.image_id)
            )
        args = [
            "prepare",
            "--kind",
            kind,
            "--image",
            self.image_id,
            "--release-tag",
            release_tag,
            "--source-root",
            str(self.source),
            "--materials-dir",
            str(self.materials),
            "--output-dir",
            str(output or self.output),
        ]
        if timeout is not None:
            args.extend(("--command-timeout-seconds", str(timeout)))
        return self.cli(*args)

    def test_command_timeout_cancellation_caps_and_exit_status(self) -> None:
        command = [
            sys.executable,
            "-c",
            "import sys; sys.stdout.write('x' * 139); sys.stderr.write('y' * 139); raise SystemExit(7)",
        ]
        result = image_distribution.execute(
            command, timeout=3, stdout_limit=16, stdout_tail_limit=8, stderr_limit=8
        )
        self.assertEqual(result.returncode, 7)
        self.assertEqual(len(result.stdout), 17)
        self.assertEqual(len(result.stdout_tail), 8)
        self.assertEqual(len(result.stderr), 8)

        child_pid_file = self.base / "timeout-child.pid"
        child_code = (
            "import subprocess,sys,time; "
            "child=subprocess.Popen([sys.executable,'-c','import time; time.sleep(30)']); "
            "open(sys.argv[1],'w').write(str(child.pid)); time.sleep(30)"
        )
        timeout_output = self.base / "timeout-output"
        timeout_logs = timeout_output / "command-logs"
        timeout_logs.mkdir(parents=True)
        timeout_cleanup_failure = OSError("injected process group cleanup failure")
        real_terminate = image_distribution.terminate_process_group
        timeout_processes: list[subprocess.Popen[bytes]] = []

        def timeout_cleanup_then_fail(process: subprocess.Popen[bytes]) -> None:
            timeout_processes.append(process)
            raise timeout_cleanup_failure

        with patch.object(
            image_distribution,
            "terminate_process_group",
            side_effect=timeout_cleanup_then_fail,
        ) as stop_group:
            with self.assertRaises(image_distribution.CommandTimeout) as timeout_error:
                image_distribution.record_stream_command(
                    timeout_output,
                    "timeout",
                    [sys.executable, "-c", child_code, str(child_pid_file)],
                    timeout_output / "stream.tar",
                    b"",
                    timeout=0.2,
                )
        self.assertEqual(stop_group.call_count, 1)
        self.assertIs(timeout_error.exception.__cause__, timeout_cleanup_failure)
        self.assertEqual(
            timeout_error.exception.process_group_cleanup_error,
            str(timeout_cleanup_failure),
        )
        timeout_log = (timeout_logs / "timeout.txt").read_text()
        self.assertIn("exit=timeout", timeout_log)
        self.assertIn("process_group_cleanup=failed", timeout_log)
        child_pid = int(child_pid_file.read_text())
        self.assertIsNone(timeout_processes[0].poll())
        real_terminate(timeout_processes[0])
        self.assertTrue(
            process_has_exited(child_pid), f"descendant {child_pid} survived cleanup"
        )

        cancel_pid_file = self.base / "cancel-child.pid"
        cancel_output = self.base / "cancel-output"
        (cancel_output / "command-logs").mkdir(parents=True)
        cancel_child = (
            "import os,sys,time; open(sys.argv[1],'w').write(str(os.getpid())); "
            "time.sleep(30)"
        )
        cancel_cleanup_failure = OSError("injected cancellation cleanup failure")
        cancel_processes: list[subprocess.Popen[bytes]] = []

        def cancel_cleanup_then_fail(process: subprocess.Popen[bytes]) -> None:
            cancel_processes.append(process)
            raise cancel_cleanup_failure

        def interrupt() -> None:
            import _thread

            _thread.interrupt_main()

        timer = threading.Timer(0.3, interrupt)
        with patch.object(
            image_distribution,
            "terminate_process_group",
            side_effect=cancel_cleanup_then_fail,
        ) as stop_group:
            timer.start()
            try:
                with self.assertRaises(KeyboardInterrupt) as cancel_error:
                    image_distribution.record_stream_command(
                        cancel_output,
                        "cancel",
                        [sys.executable, "-c", cancel_child, str(cancel_pid_file)],
                        cancel_output / "stream.tar",
                        b"",
                        timeout=3,
                    )
            finally:
                timer.cancel()
        self.assertEqual(stop_group.call_count, 1)
        self.assertIs(cancel_error.exception.__cause__, cancel_cleanup_failure)
        self.assertEqual(
            cancel_error.exception.process_group_cleanup_error,
            str(cancel_cleanup_failure),
        )
        cancel_pid = int(cancel_pid_file.read_text())
        self.assertIsNone(cancel_processes[0].poll())
        real_terminate(cancel_processes[0])
        with self.assertRaises(ProcessLookupError):
            os.kill(cancel_pid, 0)
        self.assertIn(
            "exit=interrupted\ntimeout_seconds=3\nprocess_group_cleanup=failed",
            (cancel_output / "command-logs/cancel.txt").read_text(),
        )

    def test_bad_command_timeouts_fail_before_output_ownership(self) -> None:
        for value in ("0", "-1", "nan", "inf"):
            with self.subTest(value=value):
                output = self.base / f"invalid-timeout-{value}"
                result = self.cli(
                    "prepare",
                    "--kind",
                    "source",
                    "--image",
                    self.image_id,
                    "--release-tag",
                    TAG,
                    "--source-root",
                    str(self.source),
                    "--materials-dir",
                    str(self.materials),
                    "--output-dir",
                    str(output),
                    "--command-timeout-seconds",
                    value,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(output.exists())

    def test_inventory_timeout_is_logged_and_exact_owned_container_removed(
        self,
    ) -> None:
        self.state["hang_inventory"] = True
        self.write_state()
        # This timeout also bounds inspect and save, which run before output is
        # owned. Leave startup margin so this test reaches the inventory stage.
        result = self.prepare(timeout=5.0)
        self.assertEqual(result.returncode, 1)
        self.assertIn("timed out", result.stderr)
        self.assertTrue((self.fake_root / "inventory.started").is_file())
        self.assertTrue(self.output.is_dir())
        self.assertFalse((self.output / "manifest.json").exists())
        self.assertTrue((self.output / "inventory.tar").is_file())
        log = (self.output / "command-logs/inventory.txt").read_text()
        self.assertIn("exit=timeout", log)
        self.assertIn("timeout_seconds=5", log)
        calls = self.docker_calls()
        self.assertIn(["rm", "--force", "a" * 64], calls)
        self.assertTrue(any(call[:2] == ["ps", "--all"] for call in calls))
        self.state = json.loads((self.fake_root / "state.json").read_text())
        self.assertFalse(self.state["container_present"])

    def test_smoke_timeout_cleans_only_captured_container_id(self) -> None:
        self.prepared_bundle()
        self.state["hang_doctor"] = True
        self.write_state()
        result = self.cli(
            "smoke",
            "--bundle-dir",
            str(self.output),
            "--command-timeout-seconds",
            "0.2",
        )
        self.assertEqual(result.returncode, 1)
        self.assertIn("timed out", result.stderr)
        calls = self.docker_calls()
        self.assertIn(["rm", "--force", "a" * 64], calls)
        self.assertTrue(any(call[:2] == ["ps", "--all"] for call in calls))
        self.state = json.loads((self.fake_root / "state.json").read_text())
        self.assertFalse(self.state["container_present"])

    def test_cleanup_query_failure_is_reported_without_masking_timeout(self) -> None:
        self.state.update(hang_inventory=True, ps_fail=True)
        self.write_state()
        result = self.prepare(timeout=5.0)
        self.assertEqual(result.returncode, 1)
        self.assertIn("timed out", result.stderr)
        self.assertTrue((self.fake_root / "inventory.started").is_file())
        self.assertIn("container cleanup failed", result.stderr)
        log = (self.output / "command-logs/inventory.txt").read_text()
        self.assertIn("exit=timeout", log)
        self.assertIn("container_cleanup=failed:", log)

    def prepared_bundle(self) -> Path:
        result = self.prepare()
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        return self.output

    def docker_calls(self) -> list[list[str]]:
        path = self.fake_root / "calls.jsonl"
        return (
            [json.loads(line) for line in path.read_text().splitlines()]
            if path.exists()
            else []
        )

    def test_archive_json_reader_accepts_production_limit_and_rejects_before_read(
        self,
    ) -> None:
        class Archive:
            def __init__(self, payload: bytes) -> None:
                self.payload = payload
                self.read_attempted = False

            def extractfile(self, _item: tarfile.TarInfo) -> io.BytesIO:
                self.read_attempted = True
                return io.BytesIO(self.payload)

        limit = image_distribution.MAX_ARCHIVE_JSON_BYTES
        boundary_item = tarfile.TarInfo("boundary.json")
        boundary_item.size = limit
        boundary_archive = Archive(b" " * limit)
        boundary_data = image_distribution.read_archive_json_bytes(
            boundary_archive, boundary_item, "fixture metadata"
        )
        self.assertEqual(len(boundary_data), limit)
        self.assertEqual(boundary_data[:1], b" ")
        self.assertEqual(boundary_data[-1:], b" ")
        self.assertTrue(boundary_archive.read_attempted)

        oversized_item = tarfile.TarInfo("oversized.json")
        oversized_item.size = limit + 1
        oversized_archive = Archive(b"")
        with self.assertRaisesRegex(
            image_distribution.Failure, "fixture metadata exceeds metadata size limit"
        ):
            image_distribution.read_archive_json_bytes(
                oversized_archive, oversized_item, "fixture metadata"
            )
        self.assertFalse(oversized_archive.read_attempted)

    def test_bundle_manifest_is_bounded_read_once_and_rejects_before_parse(
        self,
    ) -> None:
        bundle = self.prepared_bundle()
        manifest_path = bundle / "manifest.json"
        manifest = json.loads(manifest_path.read_bytes())
        limit = image_distribution.MAX_BUNDLE_MANIFEST_JSON_BYTES
        manifest["padding"] = ""
        padding_size = limit - len(image_distribution.canonical_json(manifest))
        manifest["padding"] = "x" * padding_size
        boundary = image_distribution.canonical_json(manifest)
        self.assertEqual(len(boundary), limit)
        manifest_path.write_bytes(boundary)
        self.reseal(bundle)
        verified = self.cli("verify", "--bundle-dir", str(bundle))
        self.assertEqual(verified.returncode, 0, verified.stderr or verified.stdout)

        manifest_path.write_bytes(b"x" * (limit + 1))
        rejected = self.cli("verify", "--bundle-dir", str(bundle))
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn("manifest.json exceeds metadata size limit", rejected.stderr)
        self.assertNotIn("manifest.json is invalid", rejected.stderr)

    def test_bounded_file_read_tracks_declared_size_and_detects_mutation(self) -> None:
        path = self.base / "bounded-metadata.json"
        path.write_bytes(b"tiny")
        original_open = Path.open
        requested_sizes: list[int] = []

        class ReadTracker:
            def __init__(self, stream: Any):
                self.stream = stream

            def __enter__(self):
                return self

            def __exit__(self, *_exc):
                self.stream.close()

            def read(self, size: int) -> bytes:
                requested_sizes.append(size)
                return self.stream.read(size)

        def tracked_open(target: Path, *args: Any, **kwargs: Any):
            stream = original_open(target, *args, **kwargs)
            return ReadTracker(stream) if target == path else stream

        with patch.object(Path, "open", new=tracked_open):
            self.assertEqual(
                image_distribution.read_bounded_file(path, "fixture", 1024), b"tiny"
            )
        self.assertEqual(requested_sizes, [5])

        for changed in (b"growth", b"tin"):

            def changed_open(target: Path, *args: Any, **kwargs: Any):
                if target == path:
                    return io.BytesIO(changed)
                return original_open(target, *args, **kwargs)

            with patch.object(Path, "open", new=changed_open):
                with self.assertRaisesRegex(
                    image_distribution.Failure, "changed while reading"
                ):
                    image_distribution.read_bounded_file(path, "fixture", 1024)

        def forbidden_open(target: Path, *args: Any, **kwargs: Any):
            if target == path:
                raise AssertionError("oversized metadata was opened")
            return original_open(target, *args, **kwargs)

        with patch.object(Path, "open", new=forbidden_open):
            with self.assertRaisesRegex(
                image_distribution.Failure, "exceeds metadata size limit"
            ):
                image_distribution.read_bounded_file(path, "fixture", 3)

    def test_docker_inspect_output_is_bounded_at_production_limit(self) -> None:
        row = {
            "Id": self.image_id,
            "Os": "linux",
            "Architecture": "amd64",
            "Config": {"User": "1000:1000"},
        }
        output_size = len((json.dumps([row]) + "\n").encode())
        limit = image_distribution.MAX_DOCKER_INSPECT_JSON_BYTES
        self.state["inspect_padding"] = limit - output_size
        self.write_state()
        with patch.dict(os.environ, self.env()):
            self.assertEqual(
                image_distribution.inspect_image(self.image_id),
                {"os": "linux", "architecture": "amd64", "user": "1000:1000"},
            )

        self.state["inspect_padding"] += 1
        self.write_state()
        with patch.dict(os.environ, self.env()):
            result = image_distribution.run_bounded_output(
                ["docker", "inspect", "--type", "image", self.image_id], limit
            )
        self.assertEqual(result[0], 0)
        self.assertEqual(len(result[1]), limit + 1)
        self.assertLessEqual(len(result[2]), 1200)
        with patch.dict(os.environ, self.env()):
            with self.assertRaisesRegex(
                image_distribution.Failure,
                "docker inspect output exceeds metadata size limit",
            ):
                image_distribution.inspect_image(self.image_id)

    def test_docker_archive_without_oci_metadata_remains_valid(self) -> None:
        config_name = self.image_id.removeprefix("sha256:") + ".json"
        oci_archive_name = image_config_name(self.image_id)
        entries: list[tuple[str, bytes | None, bytes | None]] = []
        with tarfile.open(
            fileobj=io.BytesIO((self.fake_root / "image.tar").read_bytes()), mode="r"
        ) as archive:
            for item in archive:
                if item.name in {"oci-layout", "index.json"}:
                    continue
                payload = archive.extractfile(item).read() if item.isfile() else None
                if item.name == oci_archive_name:
                    entries.append((config_name, payload, None))
                elif (
                    item.name.startswith("blobs/sha256/")
                    and item.name != image_layer_name()
                ):
                    continue
                elif item.name == "manifest.json":
                    manifest = json.loads(payload)
                    manifest[0]["Config"] = config_name
                    entries.append(
                        (
                            item.name,
                            json.dumps(manifest, separators=(",", ":")).encode(),
                            None,
                        )
                    )
                else:
                    entries.append((item.name, payload, None))
        docker_archive = tar_bytes(entries)
        identity = image_distribution.docker_archive_identity(
            docker_archive, self.image_id
        )
        self.assertEqual(identity["layer_count"], 1)

    def reseal(self, bundle: Path) -> None:
        manifest_path = bundle / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        artifacts: dict[str, dict[str, Any]] = {}
        for path in sorted(bundle.rglob("*")):
            if path.is_file() and path.name not in {"manifest.json", "SHA256SUMS"}:
                data = path.read_bytes()
                artifacts[path.relative_to(bundle).as_posix()] = {
                    "sha256": sha(data),
                    "bytes": len(data),
                }
        manifest["artifacts"] = artifacts
        manifest_path.write_bytes(
            (
                json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n"
            ).encode()
        )
        manifest_data = manifest_path.read_bytes()
        checksums = {
            **artifacts,
            "manifest.json": {
                "sha256": sha(manifest_data),
                "bytes": len(manifest_data),
            },
        }
        (bundle / "SHA256SUMS").write_text(
            "".join(
                f"{record['sha256']}  {name}\n"
                for name, record in sorted(checksums.items())
            ),
            encoding="ascii",
        )

    def rewrite_inventory(
        self, bundle: Path, entries: list[tuple[str, bytes | None, bytes | None]]
    ) -> None:
        (bundle / "inventory.tar").write_bytes(tar_bytes(entries))
        self.reseal(bundle)

    def load_inventory(self, bundle: Path) -> tuple[dict[str, Any], dict[str, bytes]]:
        with tarfile.open(bundle / "inventory.tar", "r") as archive:
            members = {
                item.name: archive.extractfile(item).read()
                for item in archive
                if item.isfile()
            }
        return json.loads(members["inventory.json"]), members

    def make_inventory_entries(
        self, doc: dict[str, Any], members: dict[str, bytes]
    ) -> list[tuple[str, bytes | None, bytes | None]]:
        encoded = (
            json.dumps(doc, sort_keys=True, separators=(",", ":")).encode() + b"\n"
        )
        return [
            ("inventory.json", encoded, None),
            *[
                (name, data, None)
                for name, data in members.items()
                if name != "inventory.json"
            ],
        ]

    def verify_mutated_inventory(self, mutate: Any, expected: str) -> None:
        self.bundle_index += 1
        self.output = self.base / f"mutated-inventory-{self.bundle_index}"
        bundle = self.prepared_bundle()
        doc, members = self.load_inventory(bundle)
        entries = mutate(doc, members)
        self.rewrite_inventory(bundle, entries)
        result = self.cli("verify", "--bundle-dir", str(bundle))
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(expected, result.stderr + result.stdout)
        self.assertTrue((bundle / "manifest.json").is_file())

    def test_prepare_and_verify_source_and_wheel_archives_and_inventory(self) -> None:
        for kind in ("source", "wheel"):
            with self.subTest(kind=kind):
                output = self.base / f"bundle-{kind}"
                prepared = self.prepare(kind, output)
                self.assertEqual(
                    prepared.returncode, 0, prepared.stderr or prepared.stdout
                )
                manifest = json.loads((output / "manifest.json").read_text())
                self.assertEqual(manifest["kind"], kind)
                self.assertEqual(manifest["image_id"], self.image_id)
                self.assertFalse(manifest["publication_ready"])
                self.assertIsNone(manifest["registry_digest"])
                self.assertEqual(
                    manifest["proposed_registry"], "ghcr.io/andrejorsula/blr"
                )
                self.assertEqual(manifest["archive"]["config_id"], self.image_id)
                self.assertEqual(manifest["archive"]["layers"], 1)
                self.assertEqual(manifest["source"]["dirty"], False)
                self.assertEqual(manifest["inventory"]["files"], 4)
                self.assertEqual(
                    manifest["inventory"]["missing_materials"],
                    ["fixture records unavailable corresponding source"],
                )
                self.assertEqual(
                    set(manifest["artifacts"]),
                    {
                        "image.tar",
                        "inventory.tar",
                        "recipe-inputs.tar",
                        "command-logs/inspect.txt",
                        "command-logs/save.txt",
                        "command-logs/inventory.txt",
                    }
                    | {"supplemental/UPSTREAM-NOTICE.txt"},
                )
                verify = self.cli("verify", "--bundle-dir", str(output))
                self.assertEqual(verify.returncode, 0, verify.stderr or verify.stdout)
                self.assertIn("verified", verify.stdout)
                with tarfile.open(output / "image.tar", "r") as archive:
                    entries = {item.name: item for item in archive}
                    config_name = image_config_name(self.image_id)
                    config = json.loads(
                        archive.extractfile(entries[config_name]).read()
                    )
                    sidecars = {}
                    for name, item in entries.items():
                        if not name.startswith("blobs/sha256/") or name in {
                            config_name,
                            image_layer_name(),
                        }:
                            continue
                        payload = archive.extractfile(item).read()
                        if b'"schemaVersion":2' not in payload:
                            sidecars[name] = json.loads(payload)
                    self.assertEqual(len(sidecars), 2)
                    self.assertTrue(
                        any("architecture" not in item for item in sidecars.values())
                    )
                    self.assertTrue(
                        any("architecture" in item for item in sidecars.values())
                    )
                    self.assertEqual(
                        config["rootfs"]["diff_ids"],
                        [
                            "sha256:"
                            + sha(
                                tar_bytes([("layer.txt", b"small image layer\n", None)])
                            )
                        ],
                    )
                inventory, inventory_members = self.load_inventory(output)
                self.assertEqual(inventory["kind"], kind)
                self.assertEqual(inventory["image_id"], self.image_id)
                paths = {item["path"]: item for item in inventory["files"]}
                for required in (
                    "workspace/Cargo.toml",
                    "workspace/Cargo.lock",
                    "workspace/crates/blr/src/lib.rs",
                    "notices/LICENSE-MIT",
                ):
                    self.assertIn(required, paths)
                    self.assertEqual(
                        paths[required]["sha256"], sha(inventory_members[required])
                    )
                    self.assertGreater(paths[required]["bytes"], 0)
                self.assertTrue(inventory["missing_materials"])
                self.assertFalse(inventory["notice_scan"]["complete"])
                self.assertFalse(manifest["incomplete_materials"] == [])

    def test_prepare_records_dirty_checkout_as_unready(self) -> None:
        (self.source / "uncommitted.txt").write_text(
            "dirty checkout\n", encoding="utf-8"
        )
        result = self.prepare()
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        manifest = json.loads((self.output / "manifest.json").read_text())
        self.assertTrue(manifest["source"]["dirty"])
        self.assertTrue(manifest["source"]["status"])
        self.assertFalse(manifest["publication_ready"])

    def test_rejects_unsafe_tag_and_mutable_image_before_docker(self) -> None:
        invalid_tag = self.cli(
            "prepare",
            "--kind",
            "source",
            "--image",
            self.image_id,
            "--release-tag",
            "latest",
            "--source-root",
            str(self.source),
            "--materials-dir",
            str(self.materials),
            "--output-dir",
            str(self.output),
        )
        self.assertNotEqual(invalid_tag.returncode, 0)
        self.assertIn("safe v-prefixed tag", invalid_tag.stderr)
        mutable = self.cli(
            "prepare",
            "--kind",
            "source",
            "--image",
            "sha256:" + "a" * 63,
            "--release-tag",
            TAG,
            "--source-root",
            str(self.source),
            "--materials-dir",
            str(self.materials),
            "--output-dir",
            str(self.output),
        )
        self.assertNotEqual(mutable.returncode, 0)
        self.assertIn(
            "sha256 followed by 64 lowercase hexadecimal characters", mutable.stderr
        )
        self.assertEqual(self.docker_calls(), [])

    def test_rejects_invalid_docker_tag_grammar_and_length_before_docker(self) -> None:
        invalid_tags = (("plus-release", "v0.2.0+build"),)
        for index, (label, release_tag) in enumerate(invalid_tags):
            with self.subTest(release_tag=release_tag):
                result = self.prepare(
                    output=self.base / f"invalid-tag-{label}",
                    release_tag=release_tag,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(
                    "safe v-prefixed tag",
                    result.stderr + result.stdout,
                )
                self.assertFalse((self.base / f"invalid-tag-{label}").exists())
        overlong = self.prepare(
            output=self.base / "invalid-tag-overlong", release_tag="v" + "a" * 127
        )
        self.assertNotEqual(overlong.returncode, 0)
        self.assertIn(
            "proposed Docker tag must be at most 128 characters and use Docker tag characters",
            overlong.stderr + overlong.stdout,
        )
        self.assertFalse((self.base / "invalid-tag-overlong").exists())
        self.assertEqual(self.docker_calls(), [])

    def test_inspect_rejects_wrong_identity_platform_and_root_user(self) -> None:
        cases = (
            ({"inspect_id": "sha256:" + "a" * 64}, "exact requested image ID"),
            ({"os": "windows"}, "platform must be linux/amd64"),
            ({"architecture": "arm64"}, "platform must be linux/amd64"),
            ({"user": "root"}, "non-root user"),
        )
        for change, expected in cases:
            with self.subTest(change=change):
                self.output = self.base / ("bundle-" + str(len(self.docker_calls())))
                self.state.update(
                    inspect_id=self.image_id,
                    os="linux",
                    architecture="amd64",
                    user="1000:1000",
                )
                self.state.update(change)
                self.write_state()
                result = self.prepare(output=self.output)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr)
                self.assertFalse(self.output.exists())
        self.state.update(
            inspect_id=self.image_id, os="linux", architecture="amd64", user="1000:1000"
        )
        self.write_state()

    def test_existing_symlink_ancestor_and_inside_input_outputs_are_rejected_unchanged(
        self,
    ) -> None:
        existing = self.base / "already-there"
        existing.mkdir()
        sentinel = existing / "sentinel"
        sentinel.write_text("keep\n", encoding="utf-8")
        result = self.prepare(output=existing)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("output directory already exists", result.stderr)
        self.assertEqual(sentinel.read_text(), "keep\n")

        link = self.base / "linked-output"
        link.symlink_to(existing, target_is_directory=True)
        result = self.prepare(output=link)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("output directory already exists", result.stderr)
        self.assertEqual(sentinel.read_text(), "keep\n")

        nested_output = self.source / "bundle"
        result = self.prepare(output=nested_output)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("external to source and materials directories", result.stderr)
        self.assertFalse(nested_output.exists())
        nested_material = self.materials / "bundle"
        result = self.prepare(output=nested_material)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("external to source and materials directories", result.stderr)
        self.assertFalse(nested_material.exists())

        ancestor = self.base / "ancestor"
        ancestor_source = ancestor / "source"
        ancestor_source.mkdir(parents=True)
        ancestor_materials = ancestor / "materials"
        ancestor_materials.mkdir()
        for relative in ALLOWLIST:
            target = ancestor_source / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(self.source / relative, target)
        _fixture_git("init", "-q", str(ancestor_source))
        _fixture_git("-C", str(ancestor_source), "config", "user.name", "Fixture")
        _fixture_git(
            "-C",
            str(ancestor_source),
            "config",
            "user.email",
            "fixture@example.invalid",
        )
        _fixture_git("-C", str(ancestor_source), "add", ".")
        _fixture_git("-C", str(ancestor_source), "commit", "-qm", "fixture source")
        (ancestor_materials / "notice").write_text("material\n", encoding="utf-8")
        result = self.cli(
            "prepare",
            "--kind",
            "source",
            "--image",
            self.image_id,
            "--release-tag",
            TAG,
            "--source-root",
            str(ancestor_source),
            "--materials-dir",
            str(ancestor_materials),
            "--output-dir",
            str(ancestor),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("output directory already exists", result.stderr)
        self.assertTrue((ancestor_source / "Cargo.lock").is_file())

    def test_save_failure_and_success_without_archive_keep_partial_output_without_manifest(
        self,
    ) -> None:
        self.state["fail"] = {
            "save": {"exit": 23, "message": "injected disk-full save failure"}
        }
        self.write_state()
        result = self.prepare()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("save command failed with exit 23", result.stderr)
        self.assertIn(
            "injected disk-full save failure",
            (self.output / "command-logs/save.txt").read_text(),
        )
        self.assertFalse((self.output / "manifest.json").exists())
        self.assertTrue(self.output.is_dir())

        self.output = self.base / "no-archive"
        self.state["fail"] = {}
        self.state["save_no_output"] = True
        self.write_state()
        result = self.prepare(output=self.output)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("image.tar", result.stderr)
        self.assertFalse((self.output / "manifest.json").exists())
        self.assertTrue(self.output.is_dir())

    def test_verify_rejects_wrong_manifest_kind_source_tag_and_publication_claim(
        self,
    ) -> None:
        # The kind, source and dirty cases edit manifest.json without resealing, so they
        # prove tamper detection (SHA256SUMS) only; the resealed test below proves what
        # verify promises about those fields.
        mutations = (
            (
                "kind",
                lambda doc: (
                    doc.__setitem__("kind", "wheel"),
                    doc.__setitem__("proposed_tag", "v0.2.0-blender5.3.0-wheel"),
                ),
                "SHA256SUMS does not match bundle files",
            ),
            (
                "source",
                lambda doc: doc["source"].__setitem__("head", "f" * 40),
                "SHA256SUMS does not match bundle files",
            ),
            (
                "dirty",
                lambda doc: (
                    doc["source"].__setitem__("dirty", True),
                    doc["source"].__setitem__("status", [" M README.md"]),
                ),
                "SHA256SUMS does not match bundle files",
            ),
            (
                "tag",
                lambda doc: doc.__setitem__("release_tag", "v9.9.9"),
                "manifest release tag does not match proposed tag",
            ),
            (
                "publication",
                lambda doc: doc.__setitem__("publication_ready", True),
                "publication readiness claim",
            ),
        )
        for label, mutate, expected in mutations:
            with self.subTest(label=label):
                self.output = self.base / ("manifest-" + label)
                self.prepared_bundle()
                manifest_path = self.output / "manifest.json"
                manifest = json.loads(manifest_path.read_text())
                mutate(manifest)
                manifest_path.write_text(
                    json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n"
                )
                result = self.cli("verify", "--bundle-dir", str(self.output))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr + result.stdout)

    def resealed_manifest_verify(
        self, label: str, mutate: Any
    ) -> subprocess.CompletedProcess[str]:
        bundle = self.base / f"resealed-{label}"
        result = self.prepare(output=bundle)
        self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
        manifest_path = bundle / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        mutate(manifest)
        manifest_path.write_text(
            json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n",
            encoding="utf-8",
        )
        self.reseal(bundle)
        return self.cli("verify", "--bundle-dir", str(bundle))

    def test_verify_resealed_kind_and_source_fields_keep_their_semantic_checks(
        self,
    ) -> None:
        """With SHA256SUMS rebound, verify still enforces what it promises: the
        manifest kind matches the inventory, the source head is a hex object ID and
        the dirty flag agrees with the recorded status rows."""
        rejected = (
            (
                "kind",
                lambda doc: (
                    doc.__setitem__("kind", "wheel"),
                    doc.__setitem__(
                        "proposed_tag", f"{doc['release_tag']}-blender5.3.0-wheel"
                    ),
                ),
                "inventory format or kind does not match bundle",
            ),
            (
                "head-format",
                lambda doc: doc["source"].__setitem__("head", "f" * 39),
                "manifest source anchor or dirty-tree status is invalid",
            ),
            (
                "dirty-without-status",
                lambda doc: (
                    doc["source"].__setitem__("dirty", True),
                    doc["source"].__setitem__("status", []),
                ),
                "manifest source anchor or dirty-tree status is invalid",
            ),
            (
                "status-without-dirty",
                lambda doc: (
                    doc["source"].__setitem__("dirty", False),
                    doc["source"].__setitem__("status", [" M README.md"]),
                ),
                "manifest source anchor or dirty-tree status is invalid",
            ),
        )
        for label, mutate, expected in rejected:
            with self.subTest(label=label):
                verified = self.resealed_manifest_verify(label, mutate)
                self.assertNotEqual(verified.returncode, 0)
                self.assertIn(expected, verified.stderr + verified.stdout)

    def test_verify_does_not_bind_the_source_head_or_refuse_a_consistent_dirty_tree(
        self,
    ) -> None:
        """Limit, not a guarantee: verify checks the source anchor's shape only, and
        a dirty tree is reported rather than refused (publication_ready stays false).
        A resealed bundle with another well-formed head or a consistent dirty record
        verifies; binding the head to the image is not claimed."""
        for label, mutate in (
            ("other-head", lambda doc: doc["source"].__setitem__("head", "e" * 40)),
            (
                "consistent-dirty",
                lambda doc: (
                    doc["source"].__setitem__("dirty", True),
                    doc["source"].__setitem__("status", [" M README.md"]),
                ),
            ),
        ):
            with self.subTest(label=label):
                verified = self.resealed_manifest_verify(label, mutate)
                self.assertEqual(
                    verified.returncode, 0, verified.stderr or verified.stdout
                )

    def test_verify_rejects_resealed_invalid_proposed_docker_tags(self) -> None:
        for label, proposed_tag in (
            ("plus", "v0.2.0+build"),
            ("overlong", "v" + "a" * 128),
        ):
            with self.subTest(label=label):
                bundle = self.base / f"invalid-proposed-tag-{label}"
                result = self.prepare(output=bundle)
                self.assertEqual(result.returncode, 0, result.stderr or result.stdout)
                manifest_path = bundle / "manifest.json"
                manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
                manifest["proposed_tag"] = proposed_tag
                manifest_path.write_text(
                    json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n",
                    encoding="utf-8",
                )
                self.reseal(bundle)
                verified = self.cli("verify", "--bundle-dir", str(bundle))
                self.assertNotEqual(verified.returncode, 0)
                self.assertIn(
                    "manifest proposed Docker tag is invalid",
                    verified.stderr + verified.stdout,
                )

    def test_verify_rejects_resealed_noncanonical_proposed_registry(self) -> None:
        verified = self.resealed_manifest_verify(
            "proposed-registry",
            lambda doc: doc.__setitem__("proposed_registry", "ghcr.io/other/blr"),
        )
        self.assertNotEqual(verified.returncode, 0)
        self.assertIn(
            "manifest proposed registry is not the canonical public image name",
            verified.stderr + verified.stdout,
        )

    def test_verify_rejects_image_config_and_layer_drift_after_checksums_are_rebound(
        self,
    ) -> None:
        for label, mutate_archive, expected in (
            (
                "config",
                lambda entries: [
                    (
                        name,
                        (
                            (payload + b" ")
                            if name == image_config_name(self.image_id)
                            else payload
                        ),
                        None,
                    )
                    for name, payload, link in entries
                ],
                "Docker image config hash does not match image ID",
            ),
            (
                "layer",
                lambda entries: [
                    (
                        name,
                        (
                            tar_bytes([("layer.txt", b"tampered layer bytes\n", None)])
                            if name == image_layer_name()
                            else payload
                        ),
                        None,
                    )
                    for name, payload, link in entries
                ],
                f"OCI layer digest or rootfs diff ID mismatch: {image_layer_name()}",
            ),
        ):
            with self.subTest(label=label):
                self.output = self.base / ("archive-" + label)
                self.prepared_bundle()
                image_path = self.output / "image.tar"
                with tarfile.open(image_path, "r") as archive:
                    entries = [
                        (
                            item.name,
                            archive.extractfile(item).read() if item.isfile() else None,
                            None,
                        )
                        for item in archive
                    ]
                image_path.write_bytes(tar_bytes(mutate_archive(entries)))
                self.reseal(self.output)
                result = self.cli("verify", "--bundle-dir", str(self.output))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr + result.stdout)

    def test_verify_rejects_extra_missing_symlink_duplicate_and_unsafe_docker_members(
        self,
    ) -> None:
        mutations = (
            (
                "extra",
                lambda entries: [*entries, ("unexpected", b"extra\n", None)],
                "Docker archive contains unreferenced file: unexpected",
            ),
            (
                "missing",
                lambda entries: [
                    entry for entry in entries if entry[0] != image_layer_name()
                ],
                f"Docker image layer missing: {image_layer_name()}",
            ),
            (
                "symlink",
                lambda entries: [
                    (
                        (name, None, "elsewhere")
                        if name == image_layer_name()
                        else (name, payload, None)
                    )
                    for name, payload, _link in entries
                ],
                f"unsafe Docker image archive entry type: {image_layer_name()}",
            ),
            (
                "duplicate",
                lambda entries: [*entries, entries[1]],
                "duplicate Docker image archive path",
            ),
            (
                "unsafe",
                lambda entries: [*entries, ("../escape", b"bad\n", None)],
                "unsafe archive path",
            ),
        )
        for label, mutate, expected in mutations:
            with self.subTest(label=label):
                self.output = self.base / ("docker-member-" + label)
                self.prepared_bundle()
                image_path = self.output / "image.tar"
                with tarfile.open(image_path, "r") as archive:
                    entries = [
                        (
                            item.name,
                            archive.extractfile(item).read() if item.isfile() else None,
                            None,
                        )
                        for item in archive
                    ]
                image_path.write_bytes(tar_bytes(mutate(entries)))
                self.reseal(self.output)
                result = self.cli("verify", "--bundle-dir", str(self.output))
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(expected, result.stderr + result.stdout)

    def test_verify_rejects_inventory_missing_notice_source_hash_extra_and_missing_files(
        self,
    ) -> None:
        def remove_category(category: str):
            def mutate(doc: dict[str, Any], members: dict[str, bytes]):
                if category == "source":
                    for row in doc["files"]:
                        if row["path"] in {
                            "workspace/Cargo.toml",
                            "workspace/Cargo.lock",
                        }:
                            row["category"] = "metadata"
                removed = {
                    row["path"]
                    for row in doc["files"]
                    if row.get("category") == category
                }
                doc["files"] = [
                    row for row in doc["files"] if row.get("category") != category
                ]
                return self.make_inventory_entries(
                    doc,
                    {
                        name: data
                        for name, data in members.items()
                        if name not in removed
                    },
                )

            return mutate

        self.verify_mutated_inventory(
            remove_category("notice"), "inventory lacks license/notice files"
        )
        self.output = self.base / "inventory-no-source"
        self.verify_mutated_inventory(
            remove_category("source"), "inventory lacks workspace source files"
        )

        def bad_hash(doc: dict[str, Any], members: dict[str, bytes]):
            doc["files"][0]["sha256"] = "0" * 64
            return self.make_inventory_entries(doc, members)

        self.verify_mutated_inventory(bad_hash, "inventory file digest mismatch")

        def other_build(doc: dict[str, Any], members: dict[str, bytes]):
            doc["runtime"]["blender_build_hash"] = "0123456789ab"
            return self.make_inventory_entries(doc, members)

        self.verify_mutated_inventory(
            other_build, "inventory Blender build hash does not match qualified image"
        )

        def extra_file(doc: dict[str, Any], members: dict[str, bytes]):
            return self.make_inventory_entries(
                doc, {**members, "unexpected.txt": b"extra\n"}
            )

        self.verify_mutated_inventory(
            extra_file, "inventory archive has extra or missing files"
        )

        def missing_file(doc: dict[str, Any], members: dict[str, bytes]):
            return self.make_inventory_entries(
                doc,
                {
                    name: data
                    for name, data in members.items()
                    if name != "workspace/Cargo.lock"
                },
            )

        self.verify_mutated_inventory(
            missing_file, "inventory file missing: workspace/Cargo.lock"
        )

        def oversized_metadata(doc: dict[str, Any], members: dict[str, bytes]):
            doc["padding"] = "x" * (16 * 1024 * 1024)
            return self.make_inventory_entries(doc, members)

        self.verify_mutated_inventory(
            oversized_metadata, "inventory.json exceeds metadata size limit"
        )

    def test_verify_streams_large_inventory_with_bounded_address_space(self) -> None:
        if resource is None or not hasattr(resource, "RLIMIT_AS"):
            self.skipTest("address-space limits are unavailable")
        limit = 64 * 1024 * 1024
        try:
            previous = resource.getrlimit(resource.RLIMIT_AS)
            if previous[1] != resource.RLIM_INFINITY and previous[1] < limit:
                self.skipTest("address-space hard limit is below 64 MiB")
            resource.setrlimit(resource.RLIMIT_AS, (limit, previous[1]))
            resource.setrlimit(resource.RLIMIT_AS, previous)
        except (OSError, ValueError) as exc:
            self.skipTest(f"address-space limit cannot be applied: {exc}")
        bundle = self.prepared_bundle()
        write_large_inventory(bundle / "inventory.tar", "source", self.image_id)
        with tarfile.open(bundle / "inventory.tar", "r") as archive:
            doc = json.load(archive.extractfile("inventory.json"))
        manifest_path = bundle / "manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        missing = doc["missing_materials"]
        manifest["inventory"] = {
            "runtime": doc["runtime"],
            "files": len(doc["files"]),
            "missing_materials": missing,
        }
        manifest["missing_materials"] = missing
        manifest_path.write_text(
            json.dumps(manifest, sort_keys=True, separators=(",", ":")) + "\n",
            encoding="utf-8",
        )
        self.reseal(bundle)

        def limit_address_space() -> None:
            resource.setrlimit(resource.RLIMIT_AS, (limit, limit))

        verified = subprocess.run(
            [sys.executable, str(SCRIPT), "verify", "--bundle-dir", str(bundle)],
            cwd=ROOT,
            env=self.env(),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            check=False,
            preexec_fn=limit_address_space,
        )
        self.assertEqual(verified.returncode, 0, verified.stderr or verified.stdout)
        self.assertIn("source image and bundle verified", verified.stdout)

    def test_verify_rejects_inventory_symlink_duplicate_and_unsafe_archive_paths(
        self,
    ) -> None:
        def symlink(doc: dict[str, Any], members: dict[str, bytes]):
            entries = self.make_inventory_entries(doc, members)
            return [*entries, ("link", None, "workspace/Cargo.lock")]

        def duplicate(doc: dict[str, Any], members: dict[str, bytes]):
            entries = self.make_inventory_entries(doc, members)
            return [*entries, entries[1]]

        def unsafe(doc: dict[str, Any], members: dict[str, bytes]):
            entries = self.make_inventory_entries(doc, members)
            return [*entries, ("../escape", b"unsafe\n", None)]

        self.verify_mutated_inventory(symlink, "unsafe inventory archive entry type")
        self.output = self.base / "inventory-duplicate"
        self.verify_mutated_inventory(duplicate, "duplicate inventory archive path")
        self.output = self.base / "inventory-unsafe"
        self.verify_mutated_inventory(unsafe, "unsafe archive path")

    def test_and_smoke_return_the_same_offline_doctor_result(self) -> None:
        self.prepared_bundle()
        tested = self.cli("test", "--bundle-dir", str(self.output))
        self.assertEqual(tested.returncode, 0, tested.stderr or tested.stdout)
        result = json.loads(tested.stdout)
        self.assertTrue(result["verified"])
        self.assertEqual(result["loaded_image_id"], self.image_id)
        self.assertTrue(
            any("doctor" in arg for call in self.docker_calls() for arg in call)
        )

        legacy = self.cli("smoke", "--bundle-dir", str(self.output))
        self.assertEqual(legacy.returncode, 0, legacy.stderr or legacy.stdout)
        self.assertEqual(json.loads(legacy.stdout), result)

        self.state["loaded_id"] = "sha256:" + "b" * 64
        self.write_state()
        wrong_id = self.cli("smoke", "--bundle-dir", str(self.output))
        self.assertNotEqual(wrong_id.returncode, 0)
        self.assertIn("did not report the exact loaded image ID", wrong_id.stderr)

        self.state.pop("loaded_id")
        self.state["doctor_output"] = (
            'bpy.version="5.3.0"\npython.version="3.13.13 (fixture)"\nstatus=unhealthy'
        )
        self.write_state()
        unhealthy = self.cli("smoke", "--bundle-dir", str(self.output))
        self.assertNotEqual(unhealthy.returncode, 0)
        self.assertIn("lacks healthy Blender 5.3.0 evidence", unhealthy.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
