#!/usr/bin/env python3
"""Collect a deterministic, bounded-material inventory from a qualified test image."""

from __future__ import annotations

import argparse
import hashlib
import importlib.metadata
import json
import os
import platform
import re
import stat
import subprocess
import sys
import tarfile
from pathlib import Path
from typing import Any, BinaryIO, Iterable

WORKSPACE = Path("/workspace")
CARGO_SOURCES = Path("/opt/cargo/registry/src")
NOTICE_ROOTS = (
    Path("/usr/share/doc"),
    Path("/usr/share/common-licenses"),
    Path("/opt/python"),
    Path("/opt/bpy"),
    Path("/opt/blr-python"),
    Path("/usr/local/lib/python3.13"),
    Path("/usr/local/LICENSE"),
    Path("/opt/rustup"),
    CARGO_SOURCES,
)
NOTICE_NAME = re.compile(r"^(?:license|copying|notice|copyright)", re.I)
WORKSPACE_EXCLUDES = {"target", ".git", ".cargo", ".blr-repository-meta-excluded"}
BLENDER_PROBE = r"""
import bpy, json, sys
print(json.dumps({
    "version": list(bpy.app.version),
    "version_string": bpy.app.version_string,
    "build_hash": (bpy.app.build_hash.decode("ascii", "replace")
                   if isinstance(bpy.app.build_hash, bytes) else str(bpy.app.build_hash)),
    "python": list(sys.version_info[:3]),
    "python_executable": sys.executable,
}, sort_keys=True))
"""
CHUNK_SIZE = 1024 * 1024
EXPECTED_BLENDER_BUILD_HASH = "d13f752e3b9c"
CARGO_ARCHIVE_ROOTS = (Path("/opt/cargo/registry/cache"),)


def fail(message: str) -> "NoReturn":
    print(f"image_inventory: {message}", file=sys.stderr)
    raise SystemExit(2)


def sha256_file(path: Path) -> tuple[str, int]:
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as stream:
        while chunk := stream.read(CHUNK_SIZE):
            digest.update(chunk)
            size += len(chunk)
    return digest.hexdigest(), size


def safe_member(base: Path, candidate: Path) -> bool:
    try:
        candidate.relative_to(base)
        return True
    except ValueError:
        return False


def add_candidate(
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
    archive_name: str,
    source: Path,
    category: str,
    origin: str,
    missing: list[str],
    *,
    allowed_root: Path | None = None,
) -> None:
    try:
        resolved = source.resolve(strict=True)
        if allowed_root is not None:
            root = allowed_root.resolve(strict=True)
            if not safe_member(root, resolved):
                missing.append(f"omitted out-of-root symlink: {source}")
                return
        mode = resolved.stat().st_mode
        if not stat.S_ISREG(mode):
            missing.append(f"omitted non-regular file: {source}")
            return
        if archive_name.startswith("/") or ".." in Path(archive_name).parts:
            missing.append(f"omitted unsafe archive path: {archive_name}")
            return
        if archive_name.startswith("workspace/") and WORKSPACE_EXCLUDES.intersection(
            Path(archive_name).parts
        ):
            missing.append(f"omitted excluded workspace path: {archive_name}")
            return
        candidates.setdefault(archive_name, (resolved, category, origin, []))
    except (OSError, RuntimeError) as error:
        missing.append(f"could not collect {source}: {error}")


def walk_regular_files(
    root: Path, missing: list[str], *, fail_on_error: bool = False
) -> Iterable[Path]:
    def onerror(error: OSError) -> None:
        message = f"could not scan {error.filename or root}: {error}"
        if fail_on_error:
            fail(message)
        missing.append(message)

    for current, directories, filenames in os.walk(
        root, followlinks=False, onerror=onerror
    ):
        current_path = Path(current)
        directories.sort()
        filenames.sort()
        for directory in list(directories):
            path = current_path / directory
            if path.is_symlink():
                directories.remove(directory)
                missing.append(f"omitted directory symlink: {path}")
        for filename in filenames:
            yield current_path / filename


def workspace_files(
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
    missing: list[str],
) -> None:
    required = ("Cargo.toml", "Cargo.lock", "README.md")
    for relative in required:
        path = WORKSPACE / relative
        if not path.is_file():
            fail(f"required copied workspace file missing: {path}")
        add_candidate(
            candidates,
            f"workspace/{relative}",
            path,
            "source",
            "copied workspace",
            missing,
            allowed_root=WORKSPACE,
        )
    source_root = WORKSPACE / "crates"
    if not source_root.is_dir():
        fail("copied /workspace/crates tree missing")
    for path in walk_regular_files(source_root, missing, fail_on_error=True):
        rel = path.relative_to(WORKSPACE)
        add_candidate(
            candidates,
            f"workspace/{rel.as_posix()}",
            path,
            "source",
            "copied workspace",
            missing,
            allowed_root=WORKSPACE,
        )
    scripts = WORKSPACE / "scripts"
    if scripts.is_dir():
        for path in walk_regular_files(scripts, missing, fail_on_error=True):
            rel = path.relative_to(WORKSPACE)
            add_candidate(
                candidates,
                f"workspace/{rel.as_posix()}",
                path,
                "source",
                "copied workspace",
                missing,
                allowed_root=WORKSPACE,
            )


def cargo_files(
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
    missing: list[str],
) -> None:
    if not CARGO_SOURCES.is_dir():
        missing.append(f"Cargo registry source directory unavailable: {CARGO_SOURCES}")
        return
    for path in walk_regular_files(CARGO_SOURCES, missing):
        rel = path.relative_to(CARGO_SOURCES)
        add_candidate(
            candidates,
            f"cargo-registry/src/{rel.as_posix()}",
            path,
            "source",
            "Cargo registry source cache",
            missing,
            allowed_root=CARGO_SOURCES,
        )


def is_notice(path: Path) -> bool:
    name = path.name
    if NOTICE_NAME.match(name):
        return True
    if name == "METADATA" and ".dist-info" in str(path):
        return True
    if ".dist-info/licenses/" in path.as_posix():
        return True
    return False


def notice_roots() -> tuple[Path, ...]:
    roots = []
    for root in NOTICE_ROOTS:
        try:
            resolved = root.resolve(strict=True)
        except (OSError, RuntimeError):
            continue
        roots.append(resolved)
    return tuple(roots)


def inside_notice_roots(path: Path, roots: tuple[Path, ...]) -> bool:
    return any(safe_member(root, path) for root in roots)


def notice_files(
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
    missing: list[str],
) -> None:
    """Collect notices through safe aliases while retaining every alias identity."""
    roots = notice_roots()
    root_count = 0
    aliases: dict[str, set[tuple[str, str]]] = {}

    def record_file(lexical: Path, resolved: Path) -> None:
        if not is_notice(lexical) and not is_notice(resolved):
            return
        archive_name = f"notices/{resolved.as_posix().lstrip('/')}"
        if archive_name not in candidates:
            add_candidate(
                candidates,
                archive_name,
                resolved,
                "notice",
                "notice scan",
                missing,
                allowed_root=resolved.parent,
            )
        if archive_name in candidates and lexical != resolved:
            aliases.setdefault(archive_name, set()).add((str(lexical), str(resolved)))

    def scan(lexical_dir: Path, resolved_dir: Path, ancestors: frozenset[Path]) -> None:
        if resolved_dir in ancestors:
            missing.append(
                f"omitted notice directory cycle: {lexical_dir} -> {resolved_dir}"
            )
            return
        next_ancestors = ancestors | {resolved_dir}
        try:
            with os.scandir(lexical_dir) as iterator:
                entries = sorted(iterator, key=lambda item: item.name)
        except OSError as error:
            missing.append(f"could not scan notice directory {lexical_dir}: {error}")
            return
        for entry in entries:
            lexical = lexical_dir / entry.name
            try:
                resolved = lexical.resolve(strict=True)
                if not inside_notice_roots(resolved, roots):
                    if lexical.is_symlink():
                        missing.append(
                            f"omitted out-of-root notice alias: {lexical} -> {resolved}"
                        )
                    continue
                mode = resolved.stat().st_mode
                if stat.S_ISDIR(mode):
                    if lexical.is_symlink() and resolved in next_ancestors:
                        missing.append(
                            f"omitted notice directory cycle: {lexical} -> {resolved}"
                        )
                        continue
                    scan(lexical, resolved, next_ancestors)
                elif stat.S_ISREG(mode):
                    record_file(lexical, resolved)
                elif lexical.is_symlink():
                    missing.append(
                        f"omitted non-regular notice alias: {lexical} -> {resolved}"
                    )
            except (OSError, RuntimeError) as error:
                missing.append(f"could not resolve notice path {lexical}: {error}")

    for configured_root in NOTICE_ROOTS:
        try:
            resolved_root = configured_root.resolve(strict=True)
            mode = resolved_root.stat().st_mode
        except (OSError, RuntimeError):
            continue
        if not inside_notice_roots(resolved_root, roots):
            missing.append(
                f"omitted out-of-root notice root: {configured_root} -> {resolved_root}"
            )
            continue
        root_count += 1
        if stat.S_ISREG(mode):
            record_file(configured_root, resolved_root)
        elif stat.S_ISDIR(mode):
            scan(configured_root, resolved_root, frozenset())

    for archive_name, entries in aliases.items():
        candidates[archive_name][3].extend(
            {"path": alias, "target": target} for alias, target in sorted(entries)
        )
    if not root_count:
        missing.append(
            "heuristic notice scan found no readable configured notice roots"
        )
    if not any(record[1] == "notice" for record in candidates.values()):
        missing.append(
            "heuristic notice scan found no license, copying, notice, copyright, or dist-info metadata files"
        )


def parse_cargo_lock(path: Path) -> list[dict[str, str]]:
    """Read only Cargo.lock package identity fields without a TOML dependency."""
    packages: list[dict[str, str]] = []
    current: dict[str, str] | None = None
    key_pattern = re.compile(
        r'^(name|version|source|checksum)\s*=\s*"((?:[^"\\]|\\.)*)"\s*$'
    )
    for line in path.read_text(encoding="utf-8").splitlines():
        if line.strip() == "[[package]]":
            if current is not None:
                packages.append(current)
            current = {}
            continue
        match = key_pattern.match(line)
        if current is not None and match:
            key, value = match.groups()
            current[key] = json.loads(f'"{value}"')
    if current is not None:
        packages.append(current)
    return packages


def cargo_archives(
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
    missing: list[str],
) -> list[dict[str, str]]:
    lock_path = WORKSPACE / "Cargo.lock"
    try:
        packages = parse_cargo_lock(lock_path)
    except (OSError, UnicodeError) as error:
        missing.append(
            f"could not read copied Cargo.lock for archive verification: {error}"
        )
        return []
    expected = [
        package
        for package in packages
        if package.get("source", "").startswith("registry+")
    ]
    coverage: list[dict[str, str]] = []
    archive_index: dict[str, list[Path]] = {}
    # Every indexed archive is either selected by a checksum-verified lock entry or reported:
    # cached bytes that no lock entry selects are omitted, never skipped silently.
    indexed: set[Path] = set()
    selected: set[Path] = set()
    for root in CARGO_ARCHIVE_ROOTS:
        if not root.is_dir():
            continue
        try:
            resolved_root = root.resolve(strict=True)
        except (OSError, RuntimeError) as error:
            missing.append(f"could not resolve Cargo archive cache {root}: {error}")
            continue
        for path in walk_regular_files(root, missing):
            if path.suffix == ".crate":
                try:
                    resolved_path = path.resolve(strict=True)
                    if not safe_member(resolved_root, resolved_path):
                        missing.append(
                            f"omitted out-of-root Cargo archive alias: {path} -> {resolved_path}"
                        )
                        continue
                except (OSError, RuntimeError) as error:
                    missing.append(f"could not resolve Cargo archive {path}: {error}")
                    continue
                archive_index.setdefault(path.name, []).append(resolved_path)
                indexed.add(resolved_path)
    for package in sorted(
        expected,
        key=lambda item: (
            item.get("name", ""),
            item.get("version", ""),
            item.get("source", ""),
        ),
    ):
        name = package.get("name", "")
        version = package.get("version", "")
        checksum = package.get("checksum", "")
        filename = f"{name}-{version}.crate"
        status = "missing-lock-checksum"
        matched: Path | None = None
        observed: list[str] = []
        valid_identity = bool(
            re.fullmatch(r"[A-Za-z0-9_-]+", name)
            and re.fullmatch(r"[A-Za-z0-9.+_-]+", version)
        )
        if not valid_identity:
            status = "invalid-lock-identity"
        elif re.fullmatch(r"[0-9a-f]{64}", checksum):
            status = "absent"
            for path in sorted(archive_index.get(filename, [])):
                digest, _size = sha256_file(path)
                observed.append(digest)
                if digest == checksum:
                    matched = path
                    break
            if matched is not None:
                status = "verified"
                selected.add(matched)
                add_candidate(
                    candidates,
                    f"cargo-registry/cache/{matched.parent.name}/{filename}",
                    matched,
                    "source",
                    "Cargo.lock checksum-verified archive",
                    missing,
                    allowed_root=matched.parent,
                )
            elif observed:
                status = "checksum-mismatch"
        row = {
            "name": name,
            "version": version,
            "source": package.get("source", ""),
            "status": status,
        }
        if checksum:
            row["expected_sha256"] = checksum
        if observed:
            row["observed_sha256"] = ",".join(sorted(set(observed)))
        coverage.append(row)
        if status != "verified":
            missing.append(f"Cargo archive {name} {version}: {status}")
    for path in sorted(indexed - selected):
        missing.append(
            f"omitted cached Cargo archive not selected by a checksum-verified Cargo.lock entry: {path}"
        )
    return coverage


def dpkg_inventory() -> list[dict[str, str]]:
    try:
        result = subprocess.run(
            [
                "dpkg-query",
                "-W",
                "-f=${binary:Package}\t${source:Package}\t${source:Version}\t${Version}\t${Architecture}\n",
            ],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )
    except (OSError, subprocess.CalledProcessError) as error:
        fail(f"dpkg package inventory failed: {error}")
    packages = []
    for line in result.stdout.splitlines():
        fields = line.split("\t")
        if len(fields) != 5:
            fail(f"unexpected dpkg-query record: {line!r}")
        packages.append(
            dict(
                zip(("package", "source", "source_version", "version", "arch"), fields)
            )
        )
    return sorted(packages, key=lambda item: (item["package"], item["arch"]))


def python_distributions(missing: list[str]) -> list[dict[str, object]]:
    results = []
    for distribution in importlib.metadata.distributions():
        metadata = distribution.metadata
        name = metadata.get("Name")
        name_source = "metadata"
        if not name:
            dist_info = Path(str(getattr(distribution, "_path", "")))
            directory = dist_info.name.removesuffix(".dist-info")
            suffix = f"-{distribution.version}"
            if directory.endswith(suffix):
                name = directory[: -len(suffix)]
                name_source = "dist-info directory"
        if not name:
            missing.append(
                f"Python distribution version {distribution.version!r} has no usable metadata or dist-info name"
            )
            continue
        license_files = sorted(
            str(path).replace("\\", "/")
            for path in (distribution.files or ())
            if ".dist-info/licenses/" in str(path).replace("\\", "/")
        )
        results.append(
            {
                "name": name,
                "name_source": name_source,
                "version": distribution.version,
                "license": metadata.get("License"),
                "metadata_license_files": license_files,
            }
        )
    return sorted(
        results, key=lambda item: (str(item["name"]).casefold(), str(item["version"]))
    )


def blender_runtime() -> dict[str, object]:
    uid = os.geteuid()
    gid = os.getegid()
    if uid <= 0:
        fail(f"qualified image collector must run as a non-root user, found uid {uid}")
    try:
        result = subprocess.run(
            [sys.executable, "-c", BLENDER_PROBE],
            check=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )
        probe = json.loads(result.stdout.strip().splitlines()[-1])
    except (
        OSError,
        subprocess.CalledProcessError,
        json.JSONDecodeError,
        IndexError,
    ) as error:
        fail(f"exact Python interpreter could not import/probe bpy: {error}")
    if probe.get("version") != [5, 2, 2] or "5.2.2" not in str(
        probe.get("version_string", "")
    ):
        fail(f"expected Blender 5.2.2, found {probe.get('version_string')!r}")
    build_hash = str(probe.get("build_hash", ""))
    if not re.fullmatch(r"[0-9a-f]{12,64}", build_hash):
        fail(f"unexpected Blender build hash: {build_hash!r}")
    if build_hash != EXPECTED_BLENDER_BUILD_HASH:
        fail(
            f"expected Blender build hash {EXPECTED_BLENDER_BUILD_HASH}, found {build_hash}"
        )
    return {
        "blender": probe["version"],
        "blender_version": probe["version_string"],
        "blender_build_hash": build_hash,
        "python": ".".join(str(part) for part in probe["python"]),
        "python_executable": probe["python_executable"],
        "platform": f"{platform.system()}-{platform.machine()}-{platform.libc_ver()[1]}",
        "uid": uid,
        "gid": gid,
    }


def missing_materials(kind: str) -> list[str]:
    material = [
        "Blender complete corresponding-source mapping remains for review, including build/install scripts and non-system components.",
        "This runtime inventory records dpkg package/source/version mappings but does not assess OS source artifacts supplied with the parent bundle.",
        "This collector does not assess Rust toolchain or rustup corresponding-source materials; Cargo registry files here are inventory evidence only.",
        "License coverage and content redistribution review remains unresolved.",
        "Workspace LICENSE-MIT and LICENSE-APACHE originals are absent from the copied image context; the parent bundle must supply exact checkout files.",
    ]
    if kind == "source":
        material.append(
            "Blender precompiled linux_x64 library bundle source/provenance closure requires separate review."
        )
    else:
        material.append(
            "Official bpy wheel build/source mapping remains separate from the source-built Blender image and requires review."
        )
    return material


def inventory_records(
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
    archive_coverage: list[dict[str, str]],
    missing: list[str],
) -> list[dict[str, object]]:
    """Hash selected files for the inventory and recheck Cargo archive lock hashes.

    Several lock sources can share one `<name>-<version>.crate` file name, so verified rows are
    keyed by that file name and their lock checksum, never by the file name alone. A
    checksum-verified archive is recorded only when its current digest equals the checksum of
    such a row; rows from different sources that pin the same checksum are confirmed by the same
    bytes. Otherwise the archive is omitted: verified rows of that file name that no recorded
    archive confirms become `checksum-mismatch`, and an archive with no such row is reported
    missing.
    """
    verified: dict[tuple[str, str], list[int]] = {}
    for index, row in enumerate(archive_coverage):
        checksum = row.get("expected_sha256", "")
        if row.get("status") == "verified" and checksum:
            filename = f"{row['name']}-{row['version']}.crate"
            verified.setdefault((filename, checksum), []).append(index)

    records: list[dict[str, object]] = []
    omitted: list[str] = []
    confirmed: set[int] = set()
    unmatched: dict[str, list[tuple[str, str]]] = {}
    for archive_name, (path, category, origin, notice_aliases) in sorted(
        candidates.items()
    ):
        digest, size = sha256_file(path)
        if origin == "Cargo.lock checksum-verified archive":
            filename = Path(archive_name).name
            rows = verified.get((filename, digest), [])
            if not rows:
                unmatched.setdefault(filename, []).append((archive_name, digest))
                omitted.append(archive_name)
                continue
            confirmed.update(rows)

        record: dict[str, object] = {
            "path": archive_name,
            "sha256": digest,
            "bytes": size,
            "category": category,
            "origin": origin,
        }
        if notice_aliases:
            record["notice_aliases"] = sorted(
                notice_aliases, key=lambda item: (item["path"], item["target"])
            )
        records.append(record)
    for filename, archives in sorted(unmatched.items()):
        stale = sorted(
            index
            for (row_filename, _checksum), rows in verified.items()
            if row_filename == filename
            for index in rows
            if index not in confirmed
        )
        if not stale:
            for archive_name, _digest in archives:
                missing.append(
                    f"Cargo archive {archive_name}: no verified Cargo.lock row matches its name, version and checksum"
                )
            continue
        observed = ",".join(sorted({digest for _archive_name, digest in archives}))
        for index in stale:
            row = archive_coverage[index]
            row["status"] = "checksum-mismatch"
            row["observed_sha256"] = observed
            missing.append(
                f"Cargo archive {row['name']} {row['version']}: checksum-mismatch"
            )
    for archive_name in omitted:
        candidates.pop(archive_name)
    return records


def make_inventory(
    kind: str, image_id: str
) -> tuple[dict[str, object], dict[str, tuple[Path, str, str, list[dict[str, str]]]]]:
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]] = {}
    missing = missing_materials(kind)
    workspace_files(candidates, missing)
    cargo_files(candidates, missing)
    if not any(
        path.endswith("/.cargo-checksum.json")
        for path in candidates
        if path.startswith("cargo-registry/src/")
    ):
        missing.append(
            "No .cargo-checksum.json sidecars were observed among collected cargo-registry/src files."
        )
    archive_coverage = cargo_archives(candidates, missing)
    notice_files(candidates, missing)
    records = inventory_records(candidates, archive_coverage, missing)
    inventory: dict[str, object] = {
        "format": "blr-image-inventory-v1",
        "image_id": image_id,
        "kind": kind,
        "runtime": blender_runtime(),
        "dpkg_packages": dpkg_inventory(),
        "python_distributions": python_distributions(missing),
        "files": records,
        "cargo_archive_coverage": archive_coverage,
        "missing_materials": sorted(set(missing)),
        "notice_scan": {
            "method": "deterministic filename and dist-info metadata heuristic over configured image roots",
            "roots": [str(root) for root in NOTICE_ROOTS],
            "alias_policy": "record lexical aliases and resolved targets inside the configured root union; omit escapes and cycles",
            "complete": False,
        },
    }
    return inventory, candidates


def write_tar(
    output: BinaryIO,
    inventory: dict[str, object],
    candidates: dict[str, tuple[Path, str, str, list[dict[str, str]]]],
) -> None:
    encoded = (
        json.dumps(inventory, sort_keys=True, indent=2, ensure_ascii=False) + "\n"
    ).encode("utf-8")
    with tarfile.open(
        fileobj=output, mode="w|", format=tarfile.USTAR_FORMAT
    ) as archive:
        for name, (path, _category, _origin, _aliases) in sorted(candidates.items()):
            info = tarfile.TarInfo(name)
            info.size = path.stat().st_size
            info.mode = 0o644
            info.mtime = 0
            info.uid = 0
            info.gid = 0
            info.uname = ""
            info.gname = ""
            info.type = tarfile.REGTYPE
            with path.open("rb") as stream:
                archive.addfile(info, stream)
        info = tarfile.TarInfo("inventory.json")
        info.size = len(encoded)
        info.mode = 0o644
        info.mtime = 0
        info.uid = 0
        info.gid = 0
        info.uname = ""
        info.gname = ""
        info.type = tarfile.REGTYPE
        import io

        archive.addfile(info, io.BytesIO(encoded))


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--kind", choices=("source", "wheel"), required=True)
    parser.add_argument("--image-id", required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", args.image_id):
        parser.error("--image-id must be a sha256-qualified immutable Docker image ID")
    return args


def main() -> None:
    args = parse_args()
    inventory, candidates = make_inventory(args.kind, args.image_id)
    write_tar(sys.stdout.buffer, inventory, candidates)


if __name__ == "__main__":
    main()
