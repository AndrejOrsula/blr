#!/usr/bin/env python3
"""Prepare a bundle, verify its contents, and run its image."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import threading
from pathlib import Path, PurePosixPath
from typing import Any

FORMAT = "blr-image-distribution-v1"
INVENTORY_FORMAT = "blr-image-inventory-v1"
REGISTRY = "ghcr.io/andrejorsula/blr"
# The accepted r4 inventory JSON files are about 2 MiB; this leaves substantial
# room for record growth while keeping parsed metadata bounded.
MAX_INVENTORY_JSON_BYTES = 16 * 1024 * 1024
MAX_ARCHIVE_JSON_BYTES = 16 * 1024 * 1024
MAX_BUNDLE_MANIFEST_JSON_BYTES = 16 * 1024 * 1024
MAX_DOCKER_INSPECT_JSON_BYTES = 16 * 1024 * 1024
DEFAULT_COMMAND_TIMEOUT_SECONDS = 3600.0
PROCESS_TERMINATE_GRACE_SECONDS = 2.0
MAX_COMMAND_STDOUT_BYTES = 16 * 1024 * 1024
MAX_COMMAND_STDERR_BYTES = 64 * 1024
EXPECTED_PYTHON = {"source": "3.13.13", "wheel": "3.13.18"}
EXPECTED_BLENDER_BUILD_HASH = "02f0899d78e3"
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
HEX64 = re.compile(r"^[0-9a-f]{64}$")
DOCKER_TAG = re.compile(r"^[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}$")
SAFE_TAG = re.compile(r"^v[A-Za-z0-9_][A-Za-z0-9_.-]{0,126}$")


class Failure(Exception):
    pass


class CommandTimeout(Failure):
    def __init__(
        self,
        args: list[str],
        timeout: float,
        stdout: bytes,
        stderr: bytes,
        stdout_tail: bytes,
    ):
        self.args = args
        self.timeout = timeout
        self.stdout = stdout
        self.stderr = stderr
        self.stdout_tail = stdout_tail
        self.process_group_cleanup_error: str | None = None
        self.cleanup_error: str | None = None
        super().__init__(f"{args[0]} command timed out after {timeout:g} seconds")


class CommandResult(subprocess.CompletedProcess[bytes]):
    def __init__(
        self,
        args: list[str],
        returncode: int,
        stdout: bytes,
        stderr: bytes,
        *,
        stdout_overflow: bool = False,
        stdout_tail: bytes = b"",
    ):
        super().__init__(args, returncode, stdout, stderr)
        self.stdout_overflow = stdout_overflow
        self.stdout_tail = stdout_tail


def terminate_process_group(process: subprocess.Popen[bytes]) -> None:
    """Stop and reap an owned session, including descendants that inherited pipes."""
    import signal

    try:
        os.killpg(process.pid, signal.SIGTERM)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=PROCESS_TERMINATE_GRACE_SECONDS)
    except subprocess.TimeoutExpired:
        pass
    # The leader can exit while a descendant remains in the owned process group.
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    process.wait()


def execute(
    args: list[str],
    *,
    timeout: float,
    input_data: bytes | None = None,
    stdout_limit: int = MAX_COMMAND_STDOUT_BYTES,
    stdout_tail_limit: int = 1200,
    stderr_limit: int = MAX_COMMAND_STDERR_BYTES,
    stdout_file: Any = None,
) -> CommandResult:
    """Run a child in its own process group and keep captured output bounded."""
    try:
        process = subprocess.Popen(
            args,
            stdin=subprocess.PIPE if input_data is not None else subprocess.DEVNULL,
            stdout=stdout_file if stdout_file is not None else subprocess.PIPE,
            stderr=subprocess.PIPE,
            start_new_session=True,
        )
    except OSError as exc:
        fail(f"could not run {args[0]}: {exc}")
    assert process.stderr is not None
    stdout_prefix = bytearray()
    stdout_tail = bytearray()
    stderr_tail = bytearray()
    stdout_overflow = False
    reader_errors: list[OSError] = []

    def drain(
        stream: Any,
        tail: bytearray,
        tail_limit: int,
        prefix: bytearray | None,
        prefix_limit: int = 0,
    ) -> None:
        nonlocal stdout_overflow
        try:
            while chunk := stream.read(64 * 1024):
                if prefix is not None:
                    remaining = prefix_limit + 1 - len(prefix)
                    if remaining > 0:
                        prefix.extend(chunk[:remaining])
                    if len(prefix) > prefix_limit or len(chunk) > max(0, remaining):
                        stdout_overflow = True
                tail.extend(chunk)
                if len(tail) > tail_limit:
                    del tail[:-tail_limit]
        except OSError as exc:
            reader_errors.append(exc)

    readers: list[threading.Thread] = []
    stdout_reader: threading.Thread | None = None
    if stdout_file is None:
        assert process.stdout is not None
        stdout_reader = threading.Thread(
            target=drain,
            args=(
                process.stdout,
                stdout_tail,
                stdout_tail_limit,
                stdout_prefix,
                stdout_limit,
            ),
            daemon=True,
        )
        readers.append(stdout_reader)
    stderr_reader = threading.Thread(
        target=drain,
        args=(process.stderr, stderr_tail, stderr_limit, None),
        daemon=True,
    )
    readers.append(stderr_reader)
    writer: threading.Thread | None = None
    process_group_stop_started = False
    process_group_cleanup_error: Exception | None = None

    def stop_process_group_once() -> None:
        nonlocal process_group_stop_started, process_group_cleanup_error
        if not process_group_stop_started:
            process_group_stop_started = True
            try:
                terminate_process_group(process)
            except Exception as exc:
                process_group_cleanup_error = exc

    def join_readers() -> None:
        for reader in readers:
            reader.join(
                timeout=(
                    PROCESS_TERMINATE_GRACE_SECONDS
                    if process_group_cleanup_error is not None
                    else None
                )
            )

    try:
        for reader in readers:
            reader.start()
        if input_data is not None:
            assert process.stdin is not None

            def write_input() -> None:
                try:
                    process.stdin.write(input_data)
                    process.stdin.close()
                except (BrokenPipeError, OSError):
                    pass

            writer = threading.Thread(target=write_input, daemon=True)
            writer.start()
        try:
            returncode = process.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            stop_process_group_once()
            join_readers()
            if writer is not None:
                writer.join(timeout=PROCESS_TERMINATE_GRACE_SECONDS)
            raise CommandTimeout(
                args,
                timeout,
                bytes(stdout_prefix),
                bytes(stderr_tail),
                bytes(stdout_tail),
            )
    except BaseException as exc:
        stop_process_group_once()
        if process_group_cleanup_error is not None:
            detail = str(process_group_cleanup_error)[-1200:]
            exc.process_group_cleanup_error = detail
            raise exc from process_group_cleanup_error
        raise
    finally:
        if process.poll() is None:
            stop_process_group_once()
        for reader in readers:
            if reader.is_alive():
                # A completed command should not leave descendants holding pipes.
                stop_process_group_once()
                reader.join(
                    timeout=(
                        PROCESS_TERMINATE_GRACE_SECONDS
                        if process_group_cleanup_error is not None
                        else None
                    )
                )
        if writer is not None and writer.is_alive():
            writer.join(timeout=PROCESS_TERMINATE_GRACE_SECONDS)
        if process.stdin is not None and not (writer and writer.is_alive()):
            process.stdin.close()
        stdout_reader_alive = stdout_reader is not None and stdout_reader.is_alive()
        if process.stdout is not None and not stdout_reader_alive:
            process.stdout.close()
        if not stderr_reader.is_alive():
            process.stderr.close()
    if reader_errors:
        fail(f"could not capture {args[0]} output: {reader_errors[0]}")
    if process_group_cleanup_error is not None:
        raise Failure(
            f"{args[0]} process group cleanup failed: {str(process_group_cleanup_error)[-1200:]}"
        ) from process_group_cleanup_error
    if stdout_file is not None:
        return CommandResult(args, returncode, b"", bytes(stderr_tail))
    return CommandResult(
        args,
        returncode,
        bytes(stdout_prefix),
        bytes(stderr_tail),
        stdout_overflow=stdout_overflow,
        stdout_tail=bytes(stdout_tail),
    )


def fail(message: str) -> None:
    raise Failure(message)


def canonical_json(value: Any) -> bytes:
    return (
        json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
        + "\n"
    ).encode()


def sha_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def hash_file(path: Path) -> tuple[str, int]:
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as stream:
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
            size += len(chunk)
    return digest.hexdigest(), size


def checked_dir(raw: str, label: str) -> Path:
    path = Path(raw)
    if not path.is_absolute():
        fail(f"{label} must be an absolute path")
    if not path.is_dir() or path.is_symlink():
        fail(f"{label} must be an existing non-symlink directory")
    resolved = path.resolve(strict=True)
    if path != resolved:
        fail(f"{label} contains a symlink or non-canonical component")
    return resolved


def preflight_output(raw: str, sources: list[Path]) -> Path:
    path = Path(raw)
    if not path.is_absolute():
        fail("--output-dir must be absolute")
    if path.exists() or path.is_symlink():
        fail("output directory already exists")
    parent = path.parent
    if (
        not parent.is_dir()
        or parent.is_symlink()
        or parent.resolve(strict=True) != parent
    ):
        fail("output parent must exist and contain no symlink components")
    for src in sources:
        if path == src or src in path.parents or path in src.parents:
            fail(
                "output directory must be external to source and materials directories"
            )
    return path


def nested(a: Path, b: Path) -> bool:
    return a == b or a in b.parents or b in a.parents


def run(
    args: list[str],
    *,
    input_data: bytes | None = None,
    timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS,
) -> CommandResult:
    result = execute(args, timeout=timeout, input_data=input_data)
    if result.stdout_overflow:
        fail(f"{args[0]} stdout exceeds {MAX_COMMAND_STDOUT_BYTES} byte limit")
    return result


def run_bounded_output(
    args: list[str],
    stdout_limit: int,
    tail_limit: int = 1200,
    timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS,
) -> tuple[int, bytes, bytes, bytes]:
    """Drain a child process while retaining bounded stdout and diagnostic tails."""
    result = execute(
        args,
        timeout=timeout,
        stdout_limit=stdout_limit,
        stdout_tail_limit=tail_limit,
        stderr_limit=tail_limit,
    )
    return result.returncode, result.stdout, result.stdout_tail, result.stderr


def cleanup_owned_container(cidfile: Path, timeout: float) -> str | None:
    """Remove and verify absence of only the container ID written to our cidfile."""
    try:
        container_id = cidfile.read_text(encoding="ascii").strip()
    except (OSError, UnicodeError):
        return "container ID was not captured in cidfile; daemon cleanup is unverified"
    if not re.fullmatch(r"[0-9a-f]{64}", container_id):
        return "container cidfile did not contain a full lowercase ID"
    budget = min(timeout, 30.0)
    remove_result: CommandResult | None = None
    remove_error: str | None = None
    try:
        remove_result = run(["docker", "rm", "--force", container_id], timeout=budget)
    except (Failure, OSError) as exc:
        remove_error = str(exc)
    try:
        query = run(
            [
                "docker",
                "ps",
                "--all",
                "--no-trunc",
                "--quiet",
                "--filter",
                f"id={container_id}",
            ],
            timeout=budget,
        )
    except (Failure, OSError) as exc:
        return f"could not verify container absence: {exc}"
    if query.returncode or query.stdout_overflow:
        detail = (query.stderr or query.stdout)[-1200:].decode(errors="replace").strip()
        return f"container absence query failed with exit {query.returncode}: {detail}"
    present_ids = query.stdout.decode(errors="replace").splitlines()
    if any(row.strip() == container_id for row in present_ids):
        detail = remove_error or (
            f"docker rm exited {remove_result.returncode}"
            if remove_result is not None and remove_result.returncode
            else "container remains after docker rm"
        )
        return f"owned container {container_id} remains: {detail}"
    if any(row.strip() and container_id.startswith(row.strip()) for row in present_ids):
        return f"container absence query returned an ambiguous ID for {container_id}"
    return None


def execute_owned_container(
    args: list[str],
    *,
    timeout: float,
    cidfile: Path,
    input_data: bytes | None = None,
    stdout_file: Any = None,
) -> CommandResult:
    try:
        return execute(
            args,
            timeout=timeout,
            input_data=input_data,
            stdout_file=stdout_file,
            stderr_limit=1200,
        )
    except BaseException as exc:
        cleanup_error = cleanup_owned_container(cidfile, timeout)
        if cleanup_error:
            if isinstance(exc, CommandTimeout):
                exc.cleanup_error = cleanup_error
            if isinstance(exc, Failure):
                exc.args = (f"{exc}; container cleanup failed: {cleanup_error}",)
            elif isinstance(exc, KeyboardInterrupt):
                print(
                    f"image distribution: container cleanup failed: {cleanup_error}",
                    file=sys.stderr,
                )
        raise


def read_bounded_file(path: Path, label: str, limit: int) -> bytes:
    """Preflight a regular file's size, then perform one bounded read."""
    size = path.stat().st_size
    if size > limit:
        fail(f"{label} exceeds metadata size limit ({limit} bytes)")
    with path.open("rb") as stream:
        data = stream.read(size + 1)
    if len(data) > limit:
        fail(f"{label} exceeds metadata size limit ({limit} bytes)")
    if len(data) != size:
        fail(f"{label} changed while reading")
    return data


def is_nonroot_user(user: str) -> bool:
    if not user:
        return False
    user_part = user.strip().split(":", 1)[0].lower()
    try:
        return int(user_part) > 0
    except ValueError:
        return user_part not in {"", "root"}


def record_command(
    output: Path,
    name: str,
    args: list[str],
    *,
    input_data: bytes | None = None,
    timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS,
) -> subprocess.CompletedProcess[bytes]:
    try:
        result = run(args, input_data=input_data, timeout=timeout)
    except CommandTimeout as exc:
        log = (
            f"argv={json.dumps(args, ensure_ascii=True)}\nexit=timeout\ntimeout_seconds={timeout:g}\n"
            "--- stdout tail ---\n"
        ).encode() + exc.stdout_tail[-1200:]
        if exc.process_group_cleanup_error:
            log += (
                f"\nprocess_group_cleanup=failed: {exc.process_group_cleanup_error}"
            ).encode()
        log += b"\n--- stderr tail ---\n" + exc.stderr[-1200:]
        (output / "command-logs" / f"{name}.txt").write_bytes(log)
        raise
    except KeyboardInterrupt as exc:
        cleanup = (
            f"\nprocess_group_cleanup=failed: {exc.process_group_cleanup_error}"
            if getattr(exc, "process_group_cleanup_error", None)
            else ""
        )
        (output / "command-logs" / f"{name}.txt").write_text(
            f"argv={json.dumps(args, ensure_ascii=True)}\nexit=interrupted\ntimeout_seconds={timeout:g}{cleanup}\n",
            encoding="utf-8",
        )
        raise
    log = (
        f"argv={json.dumps(args, ensure_ascii=True)}\nexit={result.returncode}\n--- stdout ---\n".encode()
        + result.stdout
        + b"\n--- stderr ---\n"
        + result.stderr
    )
    (output / "command-logs" / f"{name}.txt").write_bytes(log)
    if result.returncode:
        fail(f"{name} command failed with exit {result.returncode}")
    return result


def record_stream_command(
    output: Path,
    name: str,
    args: list[str],
    destination: Path,
    input_data: bytes,
    *,
    timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS,
) -> int:
    try:
        with destination.open("wb") as stream:
            result = execute(
                args,
                timeout=timeout,
                input_data=input_data,
                stdout_file=stream,
                stderr_limit=1200,
            )
    except CommandTimeout as exc:
        log = (
            f"argv={json.dumps(args, ensure_ascii=True)}\nexit=timeout\ntimeout_seconds={timeout:g}\n"
            "stdout=partial inventory.tar\n--- stderr tail ---\n"
        ).encode() + exc.stderr[-1200:]
        if exc.process_group_cleanup_error:
            log += (
                f"\nprocess_group_cleanup=failed: {exc.process_group_cleanup_error}"
            ).encode()
        (output / "command-logs" / f"{name}.txt").write_bytes(log)
        raise
    except KeyboardInterrupt as exc:
        cleanup = (
            f"\nprocess_group_cleanup=failed: {exc.process_group_cleanup_error}"
            if getattr(exc, "process_group_cleanup_error", None)
            else ""
        )
        (output / "command-logs" / f"{name}.txt").write_text(
            f"argv={json.dumps(args, ensure_ascii=True)}\nexit=interrupted\ntimeout_seconds={timeout:g}{cleanup}\n",
            encoding="utf-8",
        )
        raise
    log = (
        f"argv={json.dumps(args, ensure_ascii=True)}\nexit={result.returncode}\n"
        "stdout=inventory.tar\n--- stderr ---\n"
    ).encode() + result.stderr
    (output / "command-logs" / f"{name}.txt").write_bytes(log)
    return result.returncode


def safe_member(name: str) -> str:
    path = PurePosixPath(name)
    if (
        not name
        or path.is_absolute()
        or ".." in path.parts
        or "\\" in name
        or name.startswith("/")
        or ":" in name.split("/", 1)[0]
        or any(ord(char) < 0x20 or ord(char) == 0x7F for char in name)
    ):
        fail(f"unsafe archive path: {name!r}")
    normalized = str(path)
    if normalized in ("", "."):
        fail(f"unsafe archive path: {name!r}")
    return normalized


def tar_members(
    data: bytes, label: str
) -> dict[str, tuple[tarfile.TarInfo, bytes | None]]:
    members: dict[str, tuple[tarfile.TarInfo, bytes | None]] = {}
    try:
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:*") as archive:
            for item in archive:
                name = safe_member(item.name)
                if name in members:
                    fail(f"duplicate {label} archive path: {name}")
                if (
                    item.issym()
                    or item.islnk()
                    or item.isdev()
                    or not (item.isfile() or item.isdir())
                ):
                    fail(f"unsafe {label} archive entry type: {name}")
                payload = archive.extractfile(item).read() if item.isfile() else None
                members[name] = item, payload
    except (tarfile.TarError, OSError, EOFError) as exc:
        fail(f"invalid {label} tar archive: {exc}")
    return members


def read_archive_json_bytes(
    archive: tarfile.TarFile, item: tarfile.TarInfo, label: str
) -> bytes:
    """Read one JSON metadata entry after enforcing its declared tar size."""
    if item.size < 0:
        fail(f"{label} has a negative declared size")
    if item.size > MAX_ARCHIVE_JSON_BYTES:
        fail(f"{label} exceeds metadata size limit ({MAX_ARCHIVE_JSON_BYTES} bytes)")
    stream = archive.extractfile(item)
    if stream is None:
        fail(f"{label} is unreadable")
    data = stream.read(item.size)
    if len(data) != item.size:
        fail(f"{label} is truncated")
    return data


def docker_archive_identity(source: bytes | Path, expected_id: str) -> dict[str, Any]:
    """Inspect Docker's tar without extracting it or buffering its large layers."""
    fileobj: Any = io.BytesIO(source) if isinstance(source, bytes) else None
    try:
        with tarfile.open(
            fileobj=fileobj, name=None if fileobj else str(source), mode="r:*"
        ) as archive:
            members: dict[str, tarfile.TarInfo] = {}
            for item in archive:
                name = safe_member(item.name)
                if name in members:
                    fail(f"duplicate Docker image archive path: {name}")
                if (
                    item.issym()
                    or item.islnk()
                    or item.isdev()
                    or not (item.isfile() or item.isdir())
                ):
                    fail(f"unsafe Docker image archive entry type: {name}")
                members[name] = item
            manifest_item = members.get("manifest.json")
            if not manifest_item or not manifest_item.isfile():
                fail("Docker image archive has no manifest.json")
            manifest = json.loads(
                read_archive_json_bytes(
                    archive, manifest_item, "Docker archive metadata manifest.json"
                )
            )
            if not isinstance(manifest, list) or len(manifest) != 1:
                fail("Docker image archive must contain exactly one image")
            record = manifest[0]
            if record.get("RepoTags") not in (None, []):
                fail("Docker archive must not contain repository tags")

            expected_names = {"manifest.json"}
            oci_present = "index.json" in members or "oci-layout" in members
            layer_descriptors: list[dict[str, Any]] | None = None
            if oci_present:
                if "index.json" not in members or "oci-layout" not in members:
                    fail("OCI archive is missing index.json or oci-layout")
                try:
                    layout = json.loads(
                        read_archive_json_bytes(
                            archive,
                            members["oci-layout"],
                            "OCI archive metadata oci-layout",
                        )
                    )
                    index = json.loads(
                        read_archive_json_bytes(
                            archive,
                            members["index.json"],
                            "OCI archive metadata index.json",
                        )
                    )
                except (UnicodeDecodeError, json.JSONDecodeError):
                    fail("OCI archive layout metadata is invalid")
                if layout != {"imageLayoutVersion": "1.0.0"}:
                    fail("OCI archive layout version is unsupported")
                descriptors = (
                    index.get("manifests") if isinstance(index, dict) else None
                )
                if not isinstance(descriptors, list) or len(descriptors) != 1:
                    fail("OCI archive must contain exactly one image manifest")
                descriptor = descriptors[0]
                manifest_blob = descriptor.get("digest")
                if not isinstance(manifest_blob, str) or not re.fullmatch(
                    r"sha256:[0-9a-f]{64}", manifest_blob
                ):
                    fail("OCI manifest digest is invalid")
                manifest_blob_name = safe_member(
                    "blobs/sha256/" + manifest_blob.removeprefix("sha256:")
                )
                blob_item = members.get(manifest_blob_name)
                if not blob_item or not blob_item.isfile():
                    fail("OCI image manifest blob is missing")
                blob_data = read_archive_json_bytes(
                    archive,
                    blob_item,
                    f"OCI image manifest metadata {manifest_blob_name}",
                )
                if sha_bytes(blob_data) != manifest_blob.removeprefix("sha256:") or len(
                    blob_data
                ) != descriptor.get("size"):
                    fail("OCI image manifest blob digest or size mismatch")
                try:
                    oci_manifest = json.loads(blob_data)
                except (UnicodeDecodeError, json.JSONDecodeError):
                    fail("OCI image manifest JSON is invalid")
                oci_config = oci_manifest.get("config")
                layer_descriptors = oci_manifest.get("layers")
                if not isinstance(oci_config, dict) or not isinstance(
                    layer_descriptors, list
                ):
                    fail("OCI image manifest descriptors are invalid")
                expected_names.update({"index.json", "oci-layout", manifest_blob_name})
            else:
                oci_config = None

            config_name = safe_member(record.get("Config", ""))
            config_item = members.get(config_name)
            if not config_item or not config_item.isfile():
                fail("Docker image config is missing")
            config_data = read_archive_json_bytes(
                archive,
                config_item,
                f"Docker image config metadata {config_name}",
            )
            config_digest = "sha256:" + sha_bytes(config_data)
            if config_digest != expected_id:
                fail("Docker image config hash does not match image ID")
            if (
                oci_config is None
                and config_name != expected_id.removeprefix("sha256:") + ".json"
            ):
                fail("Docker image config path does not match image ID")
            if oci_config is not None:
                oci_config_path = "blobs/sha256/" + str(
                    oci_config.get("digest", "")
                ).removeprefix("sha256:")
                if safe_member(oci_config_path) != config_name:
                    fail("OCI config descriptor does not match Docker config path")
                if oci_config.get("digest") != expected_id or oci_config.get(
                    "size"
                ) != len(config_data):
                    fail("OCI config descriptor digest or size mismatch")
            config = json.loads(config_data)
            if config.get("os") != "linux" or config.get("architecture") != "amd64":
                fail("Docker image config platform is not linux/amd64")
            layers = record.get("Layers")
            diff_ids = config.get("rootfs", {}).get("diff_ids")
            if (
                not isinstance(layers, list)
                or not isinstance(diff_ids, list)
                or len(layers) != len(diff_ids)
                or not layers
            ):
                fail("Docker image layers do not match config rootfs diff IDs")
            if layer_descriptors is not None and len(layer_descriptors) != len(layers):
                fail("OCI layer descriptor count does not match Docker image manifest")
            for index, (layer_path, diff_id) in enumerate(zip(layers, diff_ids)):
                layer_name = safe_member(layer_path)
                layer_item = members.get(layer_name)
                if not layer_item or not layer_item.isfile():
                    fail(f"Docker image layer missing: {layer_name}")
                layer_stream = archive.extractfile(layer_item)
                if layer_stream is None:
                    fail(f"Docker image layer unreadable: {layer_name}")
                layer_desc = None
                if layer_descriptors is not None:
                    layer_desc = layer_descriptors[index]
                    layer_digest = layer_desc.get("digest")
                    layer_digest_path = safe_member(
                        "blobs/sha256/" + str(layer_digest).removeprefix("sha256:")
                    )
                    if (
                        layer_digest_path != layer_name
                        or layer_desc.get("size") != layer_item.size
                    ):
                        fail(
                            f"OCI layer descriptor path or size mismatch: {layer_name}"
                        )
                prefix = layer_stream.read(2)
                layer_stream.seek(0)
                compressed = prefix == b"\x1f\x8b"
                if layer_desc is not None and not compressed:
                    # OCI uncompressed layers use the same bytes for blob digest and rootfs diff ID.
                    raw_hash = hashlib.sha256()
                    while chunk := layer_stream.read(1024 * 1024):
                        raw_hash.update(chunk)
                    digest = "sha256:" + raw_hash.hexdigest()
                    if (
                        digest != layer_desc.get("digest")
                        or digest != diff_id
                        or layer_item.size != layer_desc.get("size")
                    ):
                        fail(
                            f"OCI layer digest or rootfs diff ID mismatch: {layer_name}"
                        )
                    continue
                if layer_desc is not None:
                    raw_hash = hashlib.sha256()
                    raw_size = 0
                    while chunk := layer_stream.read(1024 * 1024):
                        raw_hash.update(chunk)
                        raw_size += len(chunk)
                    if layer_desc.get(
                        "digest"
                    ) != "sha256:" + raw_hash.hexdigest() or raw_size != layer_desc.get(
                        "size"
                    ):
                        fail(f"OCI layer blob digest mismatch: {layer_name}")
                    layer_stream = archive.extractfile(layer_item)
                    if layer_stream is None:
                        fail(f"OCI layer blob unreadable: {layer_name}")
                    if compressed:
                        layer_stream = gzip.GzipFile(fileobj=layer_stream)
                elif compressed:
                    layer_stream = gzip.GzipFile(fileobj=layer_stream)
                try:
                    diff_hash = hashlib.sha256()
                    while chunk := layer_stream.read(1024 * 1024):
                        diff_hash.update(chunk)
                except (tarfile.TarError, OSError, EOFError) as exc:
                    fail(f"Docker image layer is invalid: {layer_name}: {exc}")
                if diff_id != "sha256:" + diff_hash.hexdigest():
                    fail(f"Docker image layer diff ID mismatch: {layer_name}")
            expected_names.update({config_name, *[safe_member(x) for x in layers]})
            actual_files = {name for name, item in members.items() if item.isfile()}
            if not expected_names.issubset(actual_files):
                fail("Docker archive contains missing files")
            for extra_name in actual_files - expected_names:
                match = re.fullmatch(r"blobs/sha256/([0-9a-f]{64})", extra_name)
                extra_item = members[extra_name]
                extra_data = read_archive_json_bytes(
                    archive,
                    extra_item,
                    f"Docker archive metadata {extra_name}",
                )
                try:
                    legacy = json.loads(extra_data)
                except (UnicodeDecodeError, json.JSONDecodeError):
                    legacy = None
                legacy_keys = {
                    "id",
                    "parent",
                    "created",
                    "container_config",
                    "os",
                    "architecture",
                    "config",
                }
                valid_legacy = (
                    isinstance(legacy, dict)
                    and set(legacy).issubset(legacy_keys)
                    and {"id", "created", "container_config", "os"}.issubset(legacy)
                    and isinstance(legacy.get("id"), str)
                    and HEX64.fullmatch(legacy["id"])
                    and isinstance(legacy.get("parent", ""), str)
                    and ("parent" not in legacy or HEX64.fullmatch(legacy["parent"]))
                    and isinstance(legacy.get("created"), str)
                    and bool(legacy["created"])
                    and isinstance(legacy.get("container_config"), dict)
                    and isinstance(legacy.get("os"), str)
                    and legacy["os"] in {"linux", "windows"}
                    and (
                        ("architecture" not in legacy and "config" not in legacy)
                        or (
                            isinstance(legacy.get("architecture"), str)
                            and legacy["architecture"] in {"amd64", "arm64"}
                            and isinstance(legacy.get("config"), dict)
                        )
                    )
                )
                if (
                    not match
                    or sha_bytes(extra_data) != match.group(1)
                    or not valid_legacy
                ):
                    fail(f"Docker archive contains unreferenced file: {extra_name}")
            expected_dirs: set[str] = set()
            for name in expected_names:
                parent = PurePosixPath(name).parent
                while str(parent) != ".":
                    expected_dirs.add(str(parent))
                    parent = parent.parent
            actual_dirs = {name for name, item in members.items() if item.isdir()}
            if not actual_dirs.issubset(expected_dirs):
                fail("Docker archive contains unreferenced directories")
            return {"config": config, "layer_count": len(layers)}
    except (tarfile.TarError, OSError, EOFError, json.JSONDecodeError) as exc:
        fail(f"invalid Docker image archive: {exc}")


def validate_inventory(source: Path, kind: str, image_id: str) -> dict[str, Any]:
    try:
        with tarfile.open(name=str(source), mode="r:*") as archive:
            members: dict[str, tarfile.TarInfo] = {}
            for item in archive:
                name = safe_member(item.name)
                if name in members:
                    fail(f"duplicate inventory archive path: {name}")
                if (
                    item.issym()
                    or item.islnk()
                    or item.isdev()
                    or not (item.isfile() or item.isdir())
                ):
                    fail(f"unsafe inventory archive entry type: {name}")
                members[name] = item
            entry = members.get("inventory.json")
            if not entry or not entry.isfile():
                fail("inventory.tar lacks inventory.json")
            if entry.size > MAX_INVENTORY_JSON_BYTES:
                fail(
                    "inventory.json exceeds metadata size limit "
                    f"({MAX_INVENTORY_JSON_BYTES} bytes)"
                )
            stream = archive.extractfile(entry)
            if stream is None:
                fail("inventory.tar lacks inventory.json")
            encoded = stream.read(entry.size + 1)
            if len(encoded) != entry.size:
                fail("inventory.json archive member is truncated")
            try:
                doc = json.loads(encoded)
            except (UnicodeDecodeError, json.JSONDecodeError):
                fail("inventory.json is invalid")
            return _validate_inventory_records(archive, members, doc, kind, image_id)
    except (tarfile.TarError, OSError, EOFError) as exc:
        fail(f"invalid inventory tar archive: {exc}")


def _validate_inventory_records(
    archive: tarfile.TarFile,
    members: dict[str, tarfile.TarInfo],
    doc: Any,
    kind: str,
    image_id: str,
) -> dict[str, Any]:
    if not isinstance(doc, dict):
        fail("inventory.json is invalid")
    if (
        doc.get("format") != INVENTORY_FORMAT
        or doc.get("kind") != kind
        or doc.get("image_id") != image_id
    ):
        fail("inventory format or kind does not match bundle")
    if not isinstance(doc.get("runtime"), dict):
        fail("inventory runtime identity is missing")
    runtime = doc["runtime"]
    if runtime.get("python") != EXPECTED_PYTHON[kind]:
        fail("inventory Python version does not match qualified image")
    if runtime.get("blender") != [5, 3, 0]:
        fail("inventory Blender version does not match qualified image")
    if runtime.get("blender_build_hash") != EXPECTED_BLENDER_BUILD_HASH:
        fail("inventory Blender build hash does not match qualified image")
    if type(runtime.get("uid")) is not int or runtime["uid"] <= 0:
        fail("inventory collector did not run as a non-root user")
    files = doc.get("files")
    if not isinstance(files, list) or not files:
        fail("inventory file list is missing or empty")
    expected = {"inventory.json"}
    names: list[str] = []
    for record in files:
        if not isinstance(record, dict):
            fail("inventory file record is invalid")
        if (
            not isinstance(record.get("sha256"), str)
            or not HEX64.fullmatch(record["sha256"])
            or type(record.get("bytes")) is not int
            or record["bytes"] < 0
            or not isinstance(record.get("category"), str)
            or not record["category"]
            or not isinstance(record.get("origin"), str)
            or not record["origin"]
        ):
            fail("inventory file record metadata is invalid")
        name = safe_member(record.get("path", ""))
        if name in expected:
            fail(f"duplicate inventory path: {name}")
        expected.add(name)
        names.append(name)
        member = members.get(name)
        if not member or not member.isfile():
            fail(f"inventory file missing: {name}")
        digest = hashlib.sha256()
        size = 0
        stream = archive.extractfile(member)
        if stream is None:
            fail(f"inventory file missing: {name}")
        while chunk := stream.read(1024 * 1024):
            digest.update(chunk)
            size += len(chunk)
        if (
            record.get("sha256") != digest.hexdigest()
            or record.get("bytes") != size
            or member.size != size
        ):
            fail(f"inventory file digest mismatch: {name}")
    if set(members) != expected or any(not item.isfile() for item in members.values()):
        fail("inventory archive has extra or missing files")
    for required in ("workspace/Cargo.toml", "workspace/Cargo.lock"):
        if required not in names or not members[required].size:
            fail(f"inventory lacks nonempty {required}")
    if not any(row.get("category") == "notice" for row in files):
        fail("inventory lacks license/notice files")
    if not any(row.get("category") == "source" for row in files):
        fail("inventory lacks workspace source files")
    return doc


def inspect_image(
    image_id: str, timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS
) -> dict[str, Any]:
    returncode, stdout, stdout_tail, stderr_tail = run_bounded_output(
        ["docker", "inspect", "--type", "image", image_id],
        MAX_DOCKER_INSPECT_JSON_BYTES,
        timeout=timeout,
    )
    if returncode:
        detail = (stderr_tail + stdout_tail).decode(errors="replace").strip()
        fail(f"docker inspect failed with exit {returncode}: {detail[-1200:]}")
    if len(stdout) > MAX_DOCKER_INSPECT_JSON_BYTES:
        fail(
            "docker inspect output exceeds metadata size limit "
            f"({MAX_DOCKER_INSPECT_JSON_BYTES} bytes)"
        )
    try:
        rows = json.loads(stdout)
        item = rows[0]
        config = item["Config"]
    except (ValueError, KeyError, IndexError, TypeError):
        fail("docker inspect returned invalid image data")
    if item.get("Id") != image_id:
        fail("docker inspect did not return the exact requested image ID")
    user = config.get("User", "")
    if not isinstance(user, str):
        fail("docker inspect returned invalid configured user")
    platform = {
        "os": item.get("Os"),
        "architecture": item.get("Architecture"),
        "user": user,
    }
    if platform["os"] != "linux" or platform["architecture"] != "amd64":
        fail("local image platform must be linux/amd64")
    if not is_nonroot_user(platform["user"]):
        fail("local image must configure a non-root user")
    return platform


def git_anchor(
    source: Path, timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS
) -> dict[str, Any]:
    def git(*args: str) -> bytes:
        result = run(["git", "-C", str(source), *args], timeout=timeout)
        if result.returncode:
            fail(f"git {' '.join(args)} failed with exit {result.returncode}")
        return result.stdout

    head = git("rev-parse", "HEAD").decode().strip()
    if not re.fullmatch(r"[0-9a-f]{40,64}", head):
        fail("git HEAD is not a full commit ID")
    status = git("status", "--porcelain=v1", "--untracked-files=all").decode(
        errors="replace"
    )
    return {"head": head, "dirty": bool(status), "status": status.splitlines()}


def add_tar_file(archive: tarfile.TarFile, name: str, path: Path) -> None:
    info = tarfile.TarInfo(name)
    info.size = path.stat().st_size
    info.mode = 0o644
    info.mtime = 0
    with path.open("rb") as stream:
        archive.addfile(info, stream)


def create_tar(paths: list[tuple[str, Path]], destination: Path) -> None:
    with tarfile.open(destination, "w", format=tarfile.PAX_FORMAT) as archive:
        for name, path in sorted(paths):
            add_tar_file(archive, name, path)


def copy_materials(source: Path, target: Path) -> dict[str, dict[str, Any]]:
    records: dict[str, dict[str, Any]] = {}
    for base, dirs, files in os.walk(source, followlinks=False):
        base_path = Path(base)
        dirs.sort()
        files.sort()
        for dirname in dirs:
            if (base_path / dirname).is_symlink():
                fail(f"materials contain symlink: {base_path / dirname}")
        for filename in files:
            src = base_path / filename
            if src.is_symlink() or not src.is_file():
                fail(f"materials must contain regular files only: {src}")
            relative = src.relative_to(source).as_posix()
            safe_member(relative)
            dst = target / relative
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(src, dst)
            digest, size = hash_file(dst)
            records[relative] = {"sha256": digest, "bytes": size}
    return records


def write_sums(output: Path) -> None:
    lines = []
    for path in sorted(output.rglob("*")):
        if path.is_symlink():
            fail(f"bundle contains symlink: {path.relative_to(output)}")
        relative = path.relative_to(output).as_posix()
        if path.is_file() and relative != "SHA256SUMS":
            digest, _ = hash_file(path)
            lines.append(f"{digest}  {relative}")
    (output / "SHA256SUMS").write_text("\n".join(lines) + "\n", encoding="ascii")


def bundle_files(directory: Path) -> dict[str, dict[str, Any]]:
    result: dict[str, dict[str, Any]] = {}
    for path in sorted(directory.rglob("*")):
        relative = path.relative_to(directory).as_posix()
        safe_member(relative)
        if path.is_symlink():
            fail(f"bundle contains symlink: {relative}")
        if path.is_file() and relative not in {"manifest.json", "SHA256SUMS"}:
            digest, size = hash_file(path)
            result[relative] = {"sha256": digest, "bytes": size}
        elif not path.is_file() and not path.is_dir():
            fail(f"bundle contains unsupported file: {relative}")
    return result


def prepare(ns: argparse.Namespace) -> None:
    import math
    import tempfile
    import uuid

    if not math.isfinite(ns.command_timeout_seconds) or ns.command_timeout_seconds <= 0:
        fail("--command-timeout-seconds must be finite and greater than zero")
    if ns.kind not in EXPECTED_PYTHON:
        fail("--kind must be source or wheel")
    if not HEX64.fullmatch(ns.image.removeprefix("sha256:")) or not ns.image.startswith(
        "sha256:"
    ):
        fail("--image must be sha256 followed by 64 lowercase hexadecimal characters")
    if not SAFE_TAG.fullmatch(ns.release_tag):
        fail("--release-tag must be a safe v-prefixed tag")
    proposed_tag = f"{ns.release_tag}-blender5.3.0-{ns.kind}"
    if not DOCKER_TAG.fullmatch(proposed_tag):
        fail(
            "proposed Docker tag must be at most 128 characters and use Docker tag characters"
        )
    source = checked_dir(ns.source_root, "--source-root")
    materials = checked_dir(ns.materials_dir, "--materials-dir")
    if nested(source, materials):
        fail("source and materials directories must not be nested")
    output = preflight_output(ns.output_dir, [source, materials])
    # Validate all read-only inputs and image identity before creating output.
    for relative in ALLOWLIST:
        path = source / relative
        if (
            path.is_symlink()
            or not path.is_file()
            or any(
                parent.is_symlink()
                for parent in path.parents
                if parent != source.parent
            )
        ):
            fail(f"required allowlisted input is missing or unsafe: {relative}")
    for base, dirs, files in os.walk(materials, followlinks=False):
        base_path = Path(base)
        if any((base_path / dirname).is_symlink() for dirname in dirs):
            fail("materials directory contains a symlink")
        if any(
            (base_path / filename).is_symlink() or not (base_path / filename).is_file()
            for filename in files
        ):
            fail("materials directory must contain regular files only")
    platform = inspect_image(ns.image, ns.command_timeout_seconds)
    anchor = git_anchor(source, ns.command_timeout_seconds)
    output.mkdir(mode=0o755)
    (output / "command-logs").mkdir()
    (output / "supplemental").mkdir()
    try:
        (output / "command-logs/inspect.txt").write_text(
            f"argv={json.dumps(['docker', 'inspect', '--type', 'image', ns.image], ensure_ascii=True)}\n"
            "exit=0\nplatform=" + canonical_json(platform).decode(),
            encoding="utf-8",
        )
        record_command(
            output,
            "save",
            ["docker", "image", "save", "-o", str(output / "image.tar"), ns.image],
            timeout=ns.command_timeout_seconds,
        )
        if (
            not (output / "image.tar").is_file()
            or (output / "image.tar").stat().st_size == 0
        ):
            fail("docker image save exited 0 without writing image.tar")
        collector = (source / "scripts/image_inventory.py").read_bytes()
        docker_args = [
            "docker",
            "run",
            "--pull",
            "never",
            "--cidfile",
            "CIDFILE",
            "--rm",
            "-i",
            "--network",
            "none",
            "--cap-drop",
            "ALL",
            "--security-opt",
            "no-new-privileges",
            "--entrypoint",
            "/bin/bash",
            ns.image,
            "-c",
            'exec "$PYO3_PYTHON" - "$@"',
            "collector",
            "--kind",
            ns.kind,
            "--image-id",
            ns.image,
        ]
        # The collector writes its tar stream to stdout.
        with tempfile.TemporaryDirectory(prefix="blr-image-distribution-") as owned_tmp:
            cidfile = Path(owned_tmp) / "container.cid"
            docker_args[docker_args.index("CIDFILE")] = str(cidfile)
            docker_args.insert(docker_args.index("--cidfile"), "--name")
            docker_args.insert(
                docker_args.index("--name") + 1,
                "blr-image-distribution-" + uuid.uuid4().hex,
            )
            try:
                with (output / "inventory.tar").open("wb") as stream:
                    inventory_result = execute_owned_container(
                        docker_args,
                        timeout=ns.command_timeout_seconds,
                        cidfile=cidfile,
                        input_data=collector,
                        stdout_file=stream,
                    )
                inventory_exit = inventory_result.returncode
                (output / "command-logs/inventory.txt").write_bytes(
                    f"argv={json.dumps(docker_args, ensure_ascii=True)}\nexit={inventory_exit}\nstdout=inventory.tar\n--- stderr tail ---\n".encode()
                    + inventory_result.stderr
                )
            except CommandTimeout as exc:
                cleanup = (
                    f"\ncontainer_cleanup=failed: {exc.cleanup_error}"
                    if exc.cleanup_error
                    else ""
                )
                process_cleanup = (
                    f"\nprocess_group_cleanup=failed: {exc.process_group_cleanup_error}"
                    if exc.process_group_cleanup_error
                    else ""
                )
                (output / "command-logs/inventory.txt").write_bytes(
                    f"argv={json.dumps(docker_args, ensure_ascii=True)}\nexit=timeout\ntimeout_seconds={ns.command_timeout_seconds:g}\nstdout=partial inventory.tar\n--- stderr tail ---\n".encode()
                    + exc.stderr[-1200:]
                    + process_cleanup.encode()
                    + cleanup.encode()
                )
                raise
            except KeyboardInterrupt as exc:
                cleanup = (
                    f"\nprocess_group_cleanup=failed: {exc.process_group_cleanup_error}"
                    if getattr(exc, "process_group_cleanup_error", None)
                    else ""
                )
                (output / "command-logs/inventory.txt").write_text(
                    f"argv={json.dumps(docker_args, ensure_ascii=True)}\nexit=interrupted\n{cleanup}",
                    encoding="utf-8",
                )
                raise
        if inventory_exit:
            fail(f"inventory command failed with exit {inventory_exit}")
        paths = [(name, source / name) for name in ALLOWLIST]
        create_tar(paths, output / "recipe-inputs.tar")
        material_records = copy_materials(materials, output / "supplemental")
        inventory = validate_inventory(output / "inventory.tar", ns.kind, ns.image)
        docker_archive = docker_archive_identity(output / "image.tar", ns.image)
        files = bundle_files(output)
        incomplete_materials = [
            "Blender corresponding source closure, including build/install scripts and non-system components, remains for review.",
            "Exact Python distribution notices and corresponding source remain for review.",
            "Rust/Cargo toolchain and dependency notice/source coverage requires review alongside supplemental material.",
            "Operating-system package notice/source coverage requires review alongside supplemental material.",
        ]
        if ns.kind == "source":
            incomplete_materials.append(
                "Source recipe precompiled Blender library bundle source/provenance closure remains for review."
            )
        else:
            incomplete_materials.append(
                "Official bpy wheel build/source mapping remains separate from the source-built Blender image."
            )
        manifest = {
            "format": FORMAT,
            "publication_ready": False,
            "registry_digest": None,
            "proposed_registry": REGISTRY,
            "proposed_tag": proposed_tag,
            "release_tag": ns.release_tag,
            "kind": ns.kind,
            "image_id": ns.image,
            "platform": platform,
            "source": anchor,
            "artifacts": files,
            "supplemental_materials": material_records,
            "inventory": {
                "runtime": inventory.get("runtime"),
                "files": len(inventory["files"]),
                "missing_materials": inventory.get("missing_materials", []),
            },
            "missing_materials": inventory.get("missing_materials", []),
            "incomplete_materials": incomplete_materials,
            "archive": {
                "sha256": files["image.tar"]["sha256"],
                "bytes": files["image.tar"]["bytes"],
                "config_id": ns.image,
                "layers": docker_archive["layer_count"],
            },
            "reproducibility": "Docker save archive bytes are not claimed bit-reproducible.",
        }
        manifest_bytes = canonical_json(manifest)
        manifest_pending = output / ".manifest.pending"
        sums_pending = output / ".SHA256SUMS.pending"
        manifest_pending.write_bytes(manifest_bytes)
        all_sums = dict(files)
        all_sums["manifest.json"] = {
            "sha256": sha_bytes(manifest_bytes),
            "bytes": len(manifest_bytes),
        }
        sums_pending.write_text(
            "".join(
                f"{meta['sha256']}  {name}\n" for name, meta in sorted(all_sums.items())
            ),
            encoding="ascii",
        )
        os.replace(sums_pending, output / "SHA256SUMS")
        os.replace(manifest_pending, output / "manifest.json")
        verify(output)
    except BaseException:
        # Keep partial evidence and hashes; a missing manifest means preparation did not complete.
        (output / "manifest.json").unlink(missing_ok=True)
        (output / ".manifest.pending").unlink(missing_ok=True)
        (output / ".SHA256SUMS.pending").unlink(missing_ok=True)
        try:
            write_sums(output)
        except OSError:
            pass
        raise


def verify(bundle: Path) -> dict[str, Any]:
    if (
        bundle.is_symlink()
        or not bundle.is_dir()
        or bundle.resolve(strict=True) != bundle
    ):
        fail("bundle directory must be an existing canonical non-symlink directory")
    manifest_path = bundle / "manifest.json"
    sums_path = bundle / "SHA256SUMS"
    for p in (manifest_path, sums_path):
        if p.is_symlink() or not p.is_file():
            fail(f"bundle is missing regular {p.name}")
    try:
        manifest_bytes = read_bounded_file(
            manifest_path,
            "manifest.json",
            MAX_BUNDLE_MANIFEST_JSON_BYTES,
        )
        manifest = json.loads(manifest_bytes)
    except (UnicodeDecodeError, json.JSONDecodeError):
        fail("manifest.json is invalid")
    if not isinstance(manifest, dict):
        fail("manifest.json root must be an object")
    if manifest_bytes != canonical_json(manifest):
        fail("manifest.json is not canonical JSON")
    if (
        manifest.get("format") != FORMAT
        or manifest.get("publication_ready") is not False
    ):
        fail("unsupported image bundle format or publication readiness claim")
    if manifest.get("registry_digest") is not None:
        fail("registry_digest must be null for a local bundle")
    kind = manifest.get("kind")
    image_id = manifest.get("image_id")
    if (
        kind not in EXPECTED_PYTHON
        or not isinstance(image_id, str)
        or not re.fullmatch(r"sha256:[0-9a-f]{64}", image_id)
    ):
        fail("bundle kind or image ID is invalid")
    release_tag = manifest.get("release_tag")
    if not isinstance(release_tag, str) or not SAFE_TAG.fullmatch(release_tag):
        fail("manifest release tag is invalid")
    if manifest.get("proposed_registry") != REGISTRY:
        fail("manifest proposed registry is not the canonical public image name")
    proposed_tag = manifest.get("proposed_tag")
    if not isinstance(proposed_tag, str) or not DOCKER_TAG.fullmatch(proposed_tag):
        fail("manifest proposed Docker tag is invalid")
    if proposed_tag != f"{release_tag}-blender5.3.0-{kind}":
        fail("manifest release tag does not match proposed tag")
    source = manifest.get("source")
    if (
        not isinstance(source, dict)
        or not isinstance(source.get("head"), str)
        or not re.fullmatch(r"[0-9a-f]{40,64}", source["head"])
        or not isinstance(source.get("dirty"), bool)
        or not isinstance(source.get("status"), list)
        or any(not isinstance(row, str) for row in source["status"])
        or source["dirty"] != bool(source["status"])
    ):
        fail("manifest source anchor or dirty-tree status is invalid")
    if (
        not isinstance(manifest.get("incomplete_materials"), list)
        or not manifest["incomplete_materials"]
    ):
        fail("manifest lacks explicit incomplete source/notice materials")
    actual = bundle_files(bundle)
    if actual != manifest.get("artifacts"):
        fail("manifest artifact inventory does not exactly match bundle files")
    all_sums = dict(actual)
    manifest_digest, manifest_size = hash_file(manifest_path)
    all_sums["manifest.json"] = {"sha256": manifest_digest, "bytes": manifest_size}
    expected_sums = "".join(
        f"{meta['sha256']}  {name}\n" for name, meta in sorted(all_sums.items())
    )
    if sums_path.read_text(encoding="ascii") != expected_sums:
        fail("SHA256SUMS does not match bundle files")
    archive_path = bundle / "image.tar"
    archive_info = docker_archive_identity(archive_path, image_id)
    archive_digest, archive_size = hash_file(archive_path)
    archive_meta = manifest.get("archive")
    if (
        not isinstance(archive_meta, dict)
        or archive_meta.get("sha256") != archive_digest
        or archive_meta.get("bytes") != archive_size
        or archive_meta.get("config_id") != image_id
        or archive_meta.get("layers") != archive_info["layer_count"]
    ):
        fail("image archive hash does not match manifest")
    inventory_doc = validate_inventory(bundle / "inventory.tar", kind, image_id)
    # Verify the deterministic recipe input tar and supplemental material records.
    recipe = tar_members((bundle / "recipe-inputs.tar").read_bytes(), "recipe inputs")
    expected_recipe = {safe_member(name) for name in ALLOWLIST}
    if set(recipe) != expected_recipe or any(
        not item.isfile() for item, _ in recipe.values()
    ):
        fail("recipe-inputs.tar does not match the allowlist")
    supplemental = manifest.get("supplemental_materials")
    if not isinstance(supplemental, dict):
        fail("supplemental materials manifest is invalid")
    actual_supplemental: dict[str, dict[str, Any]] = {}
    root = bundle / "supplemental"
    if root.exists():
        for path in root.rglob("*"):
            rel = path.relative_to(root).as_posix()
            if path.is_symlink():
                fail(f"supplemental contains symlink: {rel}")
            if path.is_file():
                digest, size = hash_file(path)
                actual_supplemental[rel] = {"sha256": digest, "bytes": size}
    if actual_supplemental != supplemental:
        fail("supplemental material inventory mismatch")
    expected_dirs = {"command-logs", "supplemental"}
    for name in actual:
        parent = PurePosixPath(name).parent
        while str(parent) != ".":
            expected_dirs.add(str(parent))
            parent = parent.parent
    actual_dirs: set[str] = set()
    for path in bundle.rglob("*"):
        if path.is_dir() and not path.is_symlink():
            actual_dirs.add(path.relative_to(bundle).as_posix())
    if actual_dirs != expected_dirs:
        fail("bundle directory inventory contains extra or missing directories")
    runtime = inventory_doc.get("runtime", {})
    python = runtime.get("python")
    if python != EXPECTED_PYTHON[kind]:
        fail("inventory Python version does not match qualified image")
    if runtime.get("blender") != [5, 3, 0]:
        fail("inventory Blender version does not match qualified image")
    if runtime.get("blender_build_hash") != EXPECTED_BLENDER_BUILD_HASH:
        fail("inventory Blender build hash does not match qualified image")
    if type(runtime.get("uid")) is not int or runtime["uid"] <= 0:
        fail("inventory collector did not run as a non-root user")
    inventory_meta = manifest.get("inventory")
    missing = inventory_doc.get("missing_materials", [])
    if (
        not isinstance(inventory_meta, dict)
        or inventory_meta.get("runtime") != runtime
        or inventory_meta.get("files") != len(inventory_doc["files"])
        or inventory_meta.get("missing_materials") != missing
        or manifest.get("missing_materials") != missing
    ):
        fail("manifest inventory summary does not match inventory.tar")
    expected_platform = {"os": "linux", "architecture": "amd64"}
    platform = manifest.get("platform")
    if (
        not isinstance(platform, dict)
        or platform.get("os") != expected_platform["os"]
        or platform.get("architecture") != expected_platform["architecture"]
    ):
        fail("manifest platform is not linux/amd64")
    if not isinstance(platform.get("user"), str) or not is_nonroot_user(
        platform["user"]
    ):
        fail("manifest image user is not non-root")
    if archive_info["config"].get("config", {}).get("User") != platform["user"]:
        fail("Docker archive configured user does not match inspected image")
    if manifest.get("publication_ready") is not False:
        fail("publication_ready must remain false")
    return {"manifest": manifest, "archive": archive_info, "inventory": inventory_doc}


def smoke(bundle: Path, timeout: float = DEFAULT_COMMAND_TIMEOUT_SECONDS) -> None:
    import tempfile
    import uuid

    info = verify(bundle)
    manifest = info["manifest"]
    image_id = manifest["image_id"]
    load = run(
        ["docker", "image", "load", "-i", str(bundle / "image.tar")],
        timeout=timeout,
    )
    if load.returncode or f"Loaded image ID: {image_id}".encode() not in load.stdout:
        fail(
            f"docker image load failed with exit {load.returncode} or did not report the exact loaded image ID"
        )
    inspected = inspect_image(image_id, timeout)
    if inspected["os"] != "linux" or inspected["architecture"] != "amd64":
        fail("loaded image platform mismatch")
    command = [
        "docker",
        "run",
        "--pull",
        "never",
        "--cidfile",
        "CIDFILE",
        "--rm",
        "--network",
        "none",
        "--cap-drop",
        "ALL",
        "--security-opt",
        "no-new-privileges",
        "--entrypoint",
        "/bin/bash",
        image_id,
        "-c",
        "cargo run --offline --locked -p blr --example doctor",
    ]
    with tempfile.TemporaryDirectory(prefix="blr-image-distribution-") as owned_tmp:
        cidfile = Path(owned_tmp) / "container.cid"
        command[command.index("CIDFILE")] = str(cidfile)
        command.insert(command.index("--cidfile"), "--name")
        command.insert(
            command.index("--name") + 1,
            "blr-image-distribution-" + uuid.uuid4().hex,
        )
        result = execute_owned_container(
            command,
            timeout=timeout,
            cidfile=cidfile,
        )
    output = (result.stdout + result.stderr).decode(errors="replace")
    if result.returncode:
        fail(f"offline doctor failed with exit {result.returncode}: {output[-2000:]}")
    fields: dict[str, str] = {}
    for line in output.splitlines():
        key, separator, value = line.partition("=")
        if separator and key in {"bpy.version", "python.version", "status"}:
            fields[key] = value.strip().strip('"')
    expected_python = EXPECTED_PYTHON[manifest["kind"]]
    if (
        fields.get("bpy.version") != "5.3.0"
        or not fields.get("python.version", "").startswith(expected_python + " ")
        or fields.get("status") != "healthy"
    ):
        fail("offline doctor output lacks healthy Blender 5.3.0 evidence")
    print(
        json.dumps(
            {
                "format": FORMAT,
                "verified": True,
                "loaded_image_id": image_id,
                "platform": inspected,
                "doctor_exit": result.returncode,
                "load_exit": load.returncode,
                "load_output": (load.stdout + load.stderr).decode(errors="replace"),
                "doctor_output": output,
            },
            sort_keys=True,
        )
    )


def parser() -> argparse.ArgumentParser:
    import math

    result = argparse.ArgumentParser(description=__doc__)

    def positive_finite_timeout(raw: str) -> float:
        try:
            value = float(raw)
        except ValueError as exc:
            raise argparse.ArgumentTypeError(
                "must be a finite number greater than zero"
            ) from exc
        if not math.isfinite(value) or value <= 0:
            raise argparse.ArgumentTypeError(
                "must be a finite number greater than zero"
            )
        return value

    sub = result.add_subparsers(dest="command", required=True)
    prep = sub.add_parser("prepare")
    prep.add_argument("--kind", required=True, choices=("source", "wheel"))
    prep.add_argument("--image", required=True)
    prep.add_argument("--release-tag", required=True)
    prep.add_argument("--source-root", required=True)
    prep.add_argument("--materials-dir", required=True)
    prep.add_argument("--output-dir", required=True)
    prep.add_argument(
        "--command-timeout-seconds",
        type=positive_finite_timeout,
        default=DEFAULT_COMMAND_TIMEOUT_SECONDS,
    )
    ver = sub.add_parser("verify")
    ver.add_argument("--bundle-dir", required=True)
    test_help = "Load the image and run its offline Blender doctor check."
    test_cmd = sub.add_parser(
        "test",
        aliases=["smoke"],
        help=test_help,
        description=test_help,
    )
    test_cmd.add_argument("--bundle-dir", required=True)
    test_cmd.add_argument(
        "--command-timeout-seconds",
        type=positive_finite_timeout,
        default=DEFAULT_COMMAND_TIMEOUT_SECONDS,
    )
    return result


def main() -> int:
    ns = parser().parse_args()
    try:
        if ns.command == "prepare":
            prepare(ns)
            print(f"image distribution: prepared {ns.kind} bundle at {ns.output_dir}")
        elif ns.command == "verify":
            result = verify(Path(ns.bundle_dir))
            print(
                f"image distribution: PASS — {result['manifest']['kind']} image and bundle verified"
            )
        else:
            smoke(Path(ns.bundle_dir), ns.command_timeout_seconds)
        return 0
    except (
        Failure,
        OSError,
        tarfile.TarError,
        ValueError,
        TypeError,
        AttributeError,
        KeyError,
    ) as exc:
        print(f"image distribution: FAIL — {exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
