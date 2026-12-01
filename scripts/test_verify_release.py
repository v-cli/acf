"""Exercise client policy/asset checks. Real Sigstore verification runs in the release workflow."""
import json
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import release
import verify_release as client


class VerificationTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.version = '0.1.0-alpha.4'
        self.commit = 'a' * 40
        with patch.object(release, 'DIST', self.directory):
            for target in release.TARGETS:
                release.asset(target, self.version).write_bytes(target.encode())
            release.inventory(self.version, self.commit)
        self.bundle = self.directory / 'release.json.sigstore.json'
        self.bundle.write_bytes(b'mock attestation')
        self.manifest = self.directory / 'release.json'

    def verify(self, **kwargs):
        client.verify(self.directory, self.version, self.commit, **kwargs)

    @patch('verify_release.subprocess.run')
    def test_release_and_rehearsal_require_different_identities(self, run):
        for rehearsal, ref in [(False, 'refs/tags/v' + self.version), (True, 'refs/heads/main')]:
            self.verify(rehearsal=rehearsal)
            cmd = run.call_args.args[0]
            self.assertEqual(cmd[cmd.index('--repo') + 1], 'v-cli/acf')
            self.assertEqual(cmd[cmd.index('--source-ref') + 1], ref)
            self.assertEqual(cmd[cmd.index('--cert-identity') + 1],
                             'https://github.com/v-cli/acf/.github/workflows/release.yml@' + ref)
            self.assertEqual(cmd[cmd.index('--source-digest') + 1], self.commit)
            self.assertTrue(run.call_args.kwargs['check'])

    @patch('verify_release.subprocess.run', side_effect=subprocess.CalledProcessError(1, 'gh'))
    def test_signature_failure_precedes_json_parsing(self, _):
        self.manifest.write_bytes(b'not json')
        with self.assertRaises(subprocess.CalledProcessError):
            self.verify()

    def test_unsigned_is_never_accepted(self):
        self.bundle.unlink()
        with self.assertRaisesRegex(ValueError, 'regular file'):
            self.verify(rehearsal=True)

    @patch('verify_release.subprocess.run')
    def test_invalid_manifest_or_metadata(self, _):
        original = self.manifest.read_bytes()
        target = next(iter(release.TARGETS))
        for field, val in [('product', 'vc'), ('commit', 'b' * 40), ('version', '1.0.0'), ('schema', True),
                           ('file', '../wrong'), ('bins', ['other']), ('bytes', 1), ('sha256', 'z' * 64)]:
            with self.subTest(field=field):
                obj = json.loads(original)
                (obj if field in obj else obj['assets'][target])[field] = val
                self.manifest.write_text(json.dumps(obj))
                with self.assertRaises(ValueError):
                    self.verify()

    @patch('verify_release.subprocess.run')
    def test_tampered_archive_and_single_target_download(self, _):
        first, second = release.TARGETS
        assets = json.loads(self.manifest.read_bytes())['assets']
        (self.directory / assets[second]['file']).unlink()
        self.verify(target=first)
        with self.assertRaises(ValueError):
            self.verify()
        path = self.directory / assets[first]['file']
        path.write_bytes(b'X' * path.stat().st_size)
        with self.assertRaisesRegex(ValueError, 'SHA-256'):
            self.verify(target=first)


if __name__ == '__main__':
    unittest.main()
