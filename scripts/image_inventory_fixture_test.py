#!/usr/bin/env python3
"""Focused temporary-tree fixtures for image inventory source collection."""

from __future__ import annotations

import hashlib
import importlib.util
import tempfile
import unittest
from pathlib import Path
from unittest import mock

MODULE_PATH = Path(__file__).with_name("image_inventory.py")
SPEC = importlib.util.spec_from_file_location("image_inventory", MODULE_PATH)
assert SPEC and SPEC.loader
inventory = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(inventory)


class NoticeAliasTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / "notices"
        self.root.mkdir()
        self.external = self.base / "external"
        self.external.mkdir()
        inventory.NOTICE_ROOTS = (self.root,)

    def collect(self):
        candidates = {}
        missing = []
        inventory.notice_files(candidates, missing)
        return candidates, missing

    def test_file_and_directory_aliases_record_target_and_deduplicate(self) -> None:
        target_dir = self.root / "vendor"
        target_dir.mkdir()
        target_file = target_dir / "LICENSE"
        target_file.write_text("license\n", encoding="utf-8")
        (self.root / "LICENSE-alias").symlink_to(target_file)
        (self.root / "vendor-alias").symlink_to(target_dir, target_is_directory=True)

        candidates, missing = self.collect()
        key = f"notices/{target_file.as_posix().lstrip('/')}"
        self.assertEqual(list(candidates), [key])
        self.assertEqual(candidates[key][0], target_file.resolve())
        self.assertEqual(
            candidates[key][3],
            [
                {"path": str(self.root / "LICENSE-alias"), "target": str(target_file)},
                {
                    "path": str(self.root / "vendor-alias" / "LICENSE"),
                    "target": str(target_file),
                },
            ],
        )
        self.assertEqual(missing, [])

    def test_cycle_and_external_escape_are_omitted(self) -> None:
        (self.root / "LICENSE").write_text("in root\n", encoding="utf-8")
        (self.root / "cycle").symlink_to(self.root, target_is_directory=True)
        outside = self.external / "COPYING"
        outside.write_text("outside\n", encoding="utf-8")
        (self.root / "outside").symlink_to(outside)

        candidates, missing = self.collect()
        self.assertEqual(len(candidates), 1)
        self.assertTrue(any("directory cycle" in item for item in missing))
        self.assertTrue(any("out-of-root notice alias" in item for item in missing))
        self.assertNotIn(str(outside), " ".join(candidates))

    def test_unreadable_scan_is_reported_without_claiming_completeness(self) -> None:
        with mock.patch.object(
            inventory.os, "scandir", side_effect=PermissionError("denied")
        ):
            candidates, missing = self.collect()
        self.assertEqual(candidates, {})
        self.assertTrue(
            any("could not scan notice directory" in item for item in missing)
        )

    def test_order_is_stable(self) -> None:
        (self.root / "z-NOTICE").write_text("z\n", encoding="utf-8")
        (self.root / "a-LICENSE").write_text("a\n", encoding="utf-8")
        first, first_missing = self.collect()
        second, second_missing = self.collect()
        self.assertEqual(list(first), sorted(first))
        self.assertEqual(list(first), list(second))
        self.assertEqual(first_missing, second_missing)


CRATES_IO = "registry+https://github.com/rust-lang/crates.io-index"
VERIFIED_ORIGIN = "Cargo.lock checksum-verified archive"
UNSELECTED = (
    "omitted cached Cargo archive not selected by a checksum-verified Cargo.lock entry"
)


class CargoArchiveTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.workspace = self.base / "workspace"
        self.workspace.mkdir()
        self.cache = self.base / "cache" / "registry-hash"
        self.cache.mkdir(parents=True)
        inventory.WORKSPACE = self.workspace
        inventory.CARGO_ARCHIVE_ROOTS = (self.base / "cache",)

    def write_lock(self, rows: list[tuple[str, ...]]) -> None:
        text = "version = 3\n\n"
        for name, version, checksum, *source in rows:
            registry = source[0] if source else CRATES_IO
            text += (
                "[[package]]\n"
                f'name = "{name}"\n'
                f'version = "{version}"\n'
                f'source = "{registry}"\n'
            )
            if checksum:
                text += f'checksum = "{checksum}"\n'
            text += "\n"
        (self.workspace / "Cargo.lock").write_text(text, encoding="utf-8")

    def test_missing_and_wrong_hashes_are_reported_and_never_included(self) -> None:
        wrong = self.cache / "wrong-1.0.0.crate"
        wrong.write_bytes(b"wrong archive")
        expected = hashlib.sha256(b"expected archive").hexdigest()
        self.write_lock([("missing", "1.0.0", expected), ("wrong", "1.0.0", expected)])
        candidates = {}
        missing = []
        coverage = inventory.cargo_archives(candidates, missing)
        self.assertEqual(
            [item["status"] for item in coverage], ["absent", "checksum-mismatch"]
        )
        self.assertEqual(candidates, {})
        self.assertTrue(
            any("Cargo archive missing 1.0.0: absent" in item for item in missing)
        )
        self.assertTrue(
            any(
                "Cargo archive wrong 1.0.0: checksum-mismatch" in item
                for item in missing
            )
        )
        self.assertIn(f"{UNSELECTED}: {wrong.resolve()}", missing)

    def test_unreferenced_cached_archives_are_reported_and_omitted(self) -> None:
        data = b"verified archive"
        (self.cache / "present-1.0.0.crate").write_bytes(data)
        stray = self.cache / "stray-9.9.9.crate"
        stray.write_bytes(b"no lock entry")
        later = self.base / "cache" / "zz-registry"
        later.mkdir()
        unvisited = later / "present-1.0.0.crate"
        unvisited.write_bytes(b"second copy never compared")
        self.write_lock([("present", "1.0.0", hashlib.sha256(data).hexdigest())])
        candidates = {}
        missing = []

        coverage = inventory.cargo_archives(candidates, missing)

        self.assertEqual([row["status"] for row in coverage], ["verified"])
        self.assertEqual(
            list(candidates), ["cargo-registry/cache/registry-hash/present-1.0.0.crate"]
        )
        self.assertEqual(
            missing,
            [
                f"{UNSELECTED}: {stray.resolve()}",
                f"{UNSELECTED}: {unvisited.resolve()}",
            ],
        )

    def test_matching_hash_is_included_and_coverage_order_is_stable(self) -> None:
        data = b"verified archive"
        (self.cache / "present-1.0.0.crate").write_bytes(data)
        checksum = hashlib.sha256(data).hexdigest()
        self.write_lock([("present", "1.0.0", checksum)])
        candidates = {}
        missing = []
        coverage = inventory.cargo_archives(candidates, missing)
        self.assertEqual(coverage[0]["status"], "verified")
        self.assertEqual(len(candidates), 1)
        self.assertEqual(next(iter(candidates.values()))[0].read_bytes(), data)
        self.assertEqual(missing, [])

    def test_archive_changed_after_selection_is_omitted_at_record_time(self) -> None:
        archive = self.cache / "changed-1.0.0.crate"
        original = b"lockfile archive"
        archive.write_bytes(original)
        checksum = hashlib.sha256(original).hexdigest()
        self.write_lock([("changed", "1.0.0", checksum)])
        candidates = {}
        missing = []

        coverage = inventory.cargo_archives(candidates, missing)
        self.assertEqual(coverage[0]["status"], "verified")
        archive.write_bytes(b"mutated after selection")

        records = inventory.inventory_records(candidates, coverage, missing)

        self.assertEqual(records, [])
        self.assertEqual(candidates, {})
        self.assertEqual(coverage[0]["status"], "checksum-mismatch")
        self.assertEqual(
            coverage[0]["observed_sha256"],
            hashlib.sha256(archive.read_bytes()).hexdigest(),
        )
        self.assertIn("Cargo archive changed 1.0.0: checksum-mismatch", missing)

    def test_same_file_name_from_two_sources_is_compared_with_its_own_row(
        self,
    ) -> None:
        other = self.base / "cache" / "other-registry"
        other.mkdir()
        crates_io = b"crates.io archive"
        mirror = b"other registry archive"
        (self.cache / "dup-1.0.0.crate").write_bytes(crates_io)
        (other / "dup-1.0.0.crate").write_bytes(mirror)
        self.write_lock(
            [
                ("dup", "1.0.0", hashlib.sha256(crates_io).hexdigest()),
                (
                    "dup",
                    "1.0.0",
                    hashlib.sha256(mirror).hexdigest(),
                    "registry+https://example.invalid/index",
                ),
            ]
        )
        candidates = {}
        missing = []
        coverage = inventory.cargo_archives(candidates, missing)
        self.assertEqual([row["status"] for row in coverage], ["verified", "verified"])
        self.assertEqual(len(candidates), 2)

        records = inventory.inventory_records(candidates, coverage, missing)

        self.assertEqual(
            [(record["path"], record["sha256"]) for record in records],
            [
                (
                    "cargo-registry/cache/other-registry/dup-1.0.0.crate",
                    hashlib.sha256(mirror).hexdigest(),
                ),
                (
                    "cargo-registry/cache/registry-hash/dup-1.0.0.crate",
                    hashlib.sha256(crates_io).hexdigest(),
                ),
            ],
        )
        self.assertEqual([row["status"] for row in coverage], ["verified", "verified"])
        self.assertEqual(len(candidates), 2)
        self.assertEqual(missing, [])

    def test_changed_archive_marks_only_the_row_it_was_selected_for(self) -> None:
        other = self.base / "cache" / "other-registry"
        other.mkdir()
        crates_io = b"crates.io archive"
        mirror = b"other registry archive"
        changed = self.cache / "dup-1.0.0.crate"
        changed.write_bytes(crates_io)
        (other / "dup-1.0.0.crate").write_bytes(mirror)
        self.write_lock(
            [
                ("dup", "1.0.0", hashlib.sha256(crates_io).hexdigest()),
                (
                    "dup",
                    "1.0.0",
                    hashlib.sha256(mirror).hexdigest(),
                    "registry+https://example.invalid/index",
                ),
            ]
        )
        candidates = {}
        missing = []
        coverage = inventory.cargo_archives(candidates, missing)
        changed.write_bytes(b"mutated after selection")

        records = inventory.inventory_records(candidates, coverage, missing)

        self.assertEqual(
            [record["path"] for record in records],
            ["cargo-registry/cache/other-registry/dup-1.0.0.crate"],
        )
        self.assertNotIn(
            "cargo-registry/cache/registry-hash/dup-1.0.0.crate", candidates
        )
        by_source = {row["source"]: row for row in coverage}
        self.assertEqual(by_source[CRATES_IO]["status"], "checksum-mismatch")
        self.assertEqual(
            by_source[CRATES_IO]["observed_sha256"],
            hashlib.sha256(b"mutated after selection").hexdigest(),
        )
        self.assertEqual(
            by_source["registry+https://example.invalid/index"]["status"], "verified"
        )
        self.assertEqual(missing, ["Cargo archive dup 1.0.0: checksum-mismatch"])

    def test_verified_origin_archive_without_verified_row_is_omitted(self) -> None:
        archive = self.cache / "orphan-1.0.0.crate"
        archive.write_bytes(b"orphan archive")
        name = "cargo-registry/cache/registry-hash/orphan-1.0.0.crate"
        for coverage in (
            [],
            [
                {
                    "name": "orphan",
                    "version": "1.0.0",
                    "source": CRATES_IO,
                    "status": "absent",
                    "expected_sha256": hashlib.sha256(b"orphan archive").hexdigest(),
                }
            ],
        ):
            with self.subTest(rows=len(coverage)):
                candidates = {name: (archive, "source", VERIFIED_ORIGIN, [])}
                missing = []

                records = inventory.inventory_records(candidates, coverage, missing)

                self.assertEqual(records, [])
                self.assertEqual(candidates, {})
                self.assertEqual(
                    missing,
                    [
                        f"Cargo archive {name}: no verified Cargo.lock row matches its name, version and checksum"
                    ],
                )

    def test_missing_lock_checksum_is_explicit(self) -> None:
        self.write_lock([("unchecked", "1.0.0", "")])
        coverage = inventory.cargo_archives({}, [])
        self.assertEqual(coverage[0]["status"], "missing-lock-checksum")

    def test_archive_symlink_escape_is_never_hashed_or_included(self) -> None:
        external = self.base / "outside.crate"
        external.write_bytes(b"outside cache")
        (self.cache / "escape-1.0.0.crate").symlink_to(external)
        checksum = hashlib.sha256(external.read_bytes()).hexdigest()
        self.write_lock([("escape", "1.0.0", checksum)])
        candidates = {}
        missing = []
        coverage = inventory.cargo_archives(candidates, missing)
        self.assertEqual(coverage[0]["status"], "absent")
        self.assertEqual(candidates, {})
        self.assertTrue(
            any("out-of-root Cargo archive alias" in item for item in missing)
        )


if __name__ == "__main__":
    unittest.main(verbosity=2)
