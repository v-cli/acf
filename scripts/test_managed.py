"""File-transaction fixtures. Real native binaries and attestations are exercised in release.yml."""
import io
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zipfile

sys.path.insert(0, str(Path(__file__).resolve().parents[1]/'src'))
import managed as m


class ManagedTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(); self.addCleanup(temp.cleanup)
        self.work = Path(temp.name).resolve()
        self.a = SimpleNamespace(action='install',root=self.work/'managed',running=None,
                                 version='1.0.0-alpha.1',bundle=self.work,commit='a'*40,gh='gh',rehearsal=True)
        self.target = m.host()
        self.bin = m.names(self.target)[0]
        self.next = '1.0.0-alpha.2'
        def snapshot(a, tmp, target, verifier):
            if target.endswith('msvc'):
                p = tmp/'payload.zip'
                with zipfile.ZipFile(p,'w') as z:
                    for name in m.names(target): z.writestr(name,a.version)
            else:
                p = tmp/'payload.tar.gz'
                with tarfile.open(p,'w:gz') as t:
                    for name in m.names(target):
                        data = a.version.encode(); member = tarfile.TarInfo(name); member.size = len(data)
                        t.addfile(member,io.BytesIO(data))
            return p
        self.copy = patch.object(m, 'checked_snapshot', side_effect=snapshot)
        self.copy.start(); self.addCleanup(self.copy.stop)
        smoke = patch.object(m,'smoke'); self.smoke=smoke.start(); self.addCleanup(smoke.stop)

    def install(self):
        a=self.a; m.apply(a,None); self.assertEqual(m.active(a.root), [a.version])
        a.running = a.root/'versions'/a.version/self.bin
        a.version=self.next; a.action='upgrade'

    def test_transaction_failure_and_retry(self):
        self.install(); a=self.a; old=m.active(a.root)
        self.smoke.side_effect = subprocess.CalledProcessError(1,['--version'])
        with self.assertRaises(subprocess.CalledProcessError): m.apply(a,None)
        self.smoke.side_effect=None
        self.assertFalse((a.root/'versions'/self.next).exists())
        with patch.object(m.os,'replace',side_effect=OSError('busy')), self.assertRaises(OSError): m.apply(a,None)
        self.assertEqual(m.active(a.root),old)
        with m.locked(a.root), self.assertRaises(OSError): m.apply(a,None)
        m.apply(a,None); self.assertEqual(m.active(a.root),[self.next,*old]); a.action='rollback'
        with self.assertRaisesRegex(ValueError,'active managed'): m.apply(a,None)
        a.running = a.root/'versions'/self.next/self.bin
        (a.root/'versions'/old[0]/self.bin).write_bytes(b'altered')
        with self.assertRaisesRegex(ValueError,'generation changed'): m.apply(a,None)
        self.assertEqual(m.active(a.root),[self.next,*old])

    def test_refuse_unknown_root_policy_launcher_and_downgrade(self):
        a=self.a; a.root.mkdir()
        with self.assertRaisesRegex(ValueError,'NEW'): m.apply(a,None)
        self.assertEqual(list(a.root.iterdir()),[]); a.root.rmdir()
        self.install(); old=m.active(a.root); a.rehearsal=False
        with self.assertRaisesRegex(ValueError,'policy'): m.apply(a,None)
        a.rehearsal=True; a.version=old[0]+'+same'
        with self.assertRaisesRegex(ValueError,'strictly newer'): m.apply(a,None)
        (a.root/'bin'/self.bin).write_bytes(b'changed')
        with self.assertRaisesRegex(ValueError,'policy'): m.apply(a,None)
        self.assertEqual(m.active(a.root),old)

    def test_escape_links_and_missing_files_rejected(self):
        stage=self.work/'stage'; stage.mkdir()
        bad=self.work/'bad.tar.gz'
        with tarfile.open(bad,'w:gz') as t:
            item=tarfile.TarInfo('acf'); item.type=tarfile.SYMTYPE; item.linkname='../outside'; t.addfile(item)
        with self.assertRaises(ValueError): m.extract(bad,stage,'x86_64-unknown-linux-gnu')
        for names in [['../outside'],['unknown','unknown2'],['acf.exe']]:
            bad=self.work/'bad.zip'
            with zipfile.ZipFile(bad,'w') as z:
                for name in names: z.writestr(name,b'X')
            with self.assertRaises(ValueError): m.extract(bad,stage,'x86_64-pc-windows-msvc')
        self.assertEqual(list(stage.iterdir()),[])

    def test_bad_and_equal_precedence(self):
        for v in ['../x','1.2.3-00','1.2.3.','1.2.3/evil','1.00.0']:
            with self.assertRaises(ValueError): m.precedence(v)
        self.assertEqual(m.precedence('1.2.3'),m.precedence('1.2.3+metadata'))
        self.assertLess(m.precedence('1.2.3-alpha.2'),m.precedence('1.2.3-alpha.10'))
