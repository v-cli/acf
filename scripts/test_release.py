"""Metadata gates without network access, a native build or release credentials."""
import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import release


class ReleaseTests(unittest.TestCase):
    def test_tag_must_match_cargo_version(self):
        script = Path(release.__file__).resolve()
        cmd = [sys.executable, str(script), "version", "--tag"]
        ver = release.version()
        self.assertEqual(subprocess.check_output(cmd + ["v" + ver], text=True).strip(), ver)
        mismatch = subprocess.run(cmd + ["v" + ver + ".wrong"], capture_output=True, text=True)
        self.assertNotEqual(mismatch.returncode, 0)
        self.assertIn("tag must be", mismatch.stderr)

    def test_inventory_requires_exact_matrix_and_hashes_each_file(self):
        ver = "1.2.3-alpha.4"
        with tempfile.TemporaryDirectory() as tmp, patch.object(release, "DIST", Path(tmp)):
            for target in release.TARGETS:
                with self.assertRaises(SystemExit):
                    release.inventory(ver, "test")
                release.asset(target, ver).write_bytes(target.encode())
            extra = Path(tmp, "unexpected")
            extra.touch()
            with self.assertRaises(SystemExit):
                release.inventory(ver, "test")
            extra.unlink()
            release.inventory(ver, "test")
            meta = json.loads(Path(tmp, "release.json").read_text())
            self.assertEqual(meta["tag"], "v" + ver)
            sums = Path(tmp, "SHA256SUMS").read_text().splitlines()
            for target, (binary, _) in release.TARGETS.items():
                item = meta["assets"][target]
                digest = hashlib.sha256(target.encode()).hexdigest()
                self.assertEqual(item["bins"], [binary])
                self.assertEqual(item["bytes"], len(target))
                self.assertEqual(item["sha256"], digest)
                self.assertIn(f"{digest}  {item['file']}", sums)


if __name__ == "__main__":
    unittest.main()
