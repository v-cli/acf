"""Run the production online transaction with fixture HTTP/attestation/native-smoke boundaries."""
import hashlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.request import Request
import zipfile

import verify_release as client
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/'src'))
import managed
import official


class Response(io.BytesIO):
    status = 200

    def __init__(self, body):
        super().__init__(body)
        self.headers = {'Content-Length': str(len(body))}


class OnlineTests(unittest.TestCase):
    def mock(self, obj, name):
        p = patch.object(obj, name)
        self.addCleanup(p.stop)
        return p.start()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory(); self.addCleanup(tmp.cleanup)
        self.work = Path(tmp.name).resolve()
        self.target = managed.host()
        self.old, self.new = '1.0.0', '1.1.0'
        self.tagsha, self.sha = 'a'*40, 'b'*40
        self.a = SimpleNamespace(action='install', version=self.old, root=self.work/'owned', bundle=self.work,
                                 rehearsal=False, commit=self.sha, gh='gh', running=None)
        self.verify = self.mock(client.subprocess, 'run')
        self.mock(managed, 'smoke')
        archive = self.work/'base'
        if self.target.endswith('msvc'):
            with zipfile.ZipFile(archive, 'w') as z:
                for n in managed.names(self.target): z.writestr(n, b'fixture')
        else:
            with tarfile.open(archive, 'w:gz') as t:
                for n in managed.names(self.target):
                    e = tarfile.TarInfo(n); e.size = 7; t.addfile(e, io.BytesIO(b'fixture'))
        self.payload = archive.read_bytes()
        def manifest(v):
            assets = {target: dict(file=f'acf-{v}-{target}{ext}', bytes=len(self.payload), bins=[binary],
                                   sha256=hashlib.sha256(self.payload).hexdigest())
                      for target, (binary, ext) in client.TARGETS.items()}
            return dict(schema=1, product='acf', version=v, tag='v'+v, commit=self.sha, assets=assets)
        base = manifest(self.old)
        (self.work/'release.json').write_text(json.dumps(base)); (self.work/'release.json.sigstore.json').write_bytes(b'mock')
        (self.work/base['assets'][self.target]['file']).write_bytes(self.payload)
        managed.apply(self.a, client.verify)
        self.verify.reset_mock()
        self.a.action, self.a.version, self.a.commit, self.a.bundle = 'online', self.new, None, None
        self.a.running = self.a.root/'versions'/self.old/managed.names(self.target)[0]
        self.m = manifest(self.new)
        self.name = self.m['assets'][self.target]['file']
        self.prefix = official.DOWNLOAD+'v1.1.0/'
        self.release = dict(tag_name='v1.1.0', draft=False, prerelease=False, target_commitish='untrusted',
                            assets=[dict(name=n,state='uploaded',browser_download_url='https://untrusted.invalid/')
                                    for n in ('release.json','release.json.sigstore.json',self.name)])
        self.ref = dict(ref='refs/tags/v1.1.0', object=dict(type='tag',sha=self.tagsha))
        self.routes = {official.API+'/releases/tags/v1.1.0':self.release, official.API+'/git/ref/tags/v1.1.0':self.ref,
                       official.API+'/git/tags/'+self.tagsha: dict(sha=self.tagsha,object=dict(type='commit',sha=self.sha)),
                       self.prefix+'release.json':self.m, self.prefix+'release.json.sigstore.json':b'mock', self.prefix+self.name:self.payload}
        self.calls = []
        self.opener = self.mock(official, 'build_opener').return_value
        self.opener.open.side_effect = self.get

    def get(self, req, timeout):
        self.assertFalse(req.has_header('Authorization'))
        self.assertGreater(timeout, 0); self.assertLessEqual(timeout, 10)
        self.calls.append(req.full_url)
        if req.full_url == self.prefix+self.name:
            self.assertEqual(self.verify.call_count, 1, 'archive fetched before verified manifest')
        value = self.routes[req.full_url]  # No link from a release or tag object is a permitted URL.
        return Response(value if isinstance(value,bytes) else json.dumps(value).encode())

    def apply(self):
        managed.apply(self.a, client.verify, official.official_snapshot)

    def unchanged(self):
        self.assertEqual(managed.active(self.a.root), [self.old]); self.assertFalse((self.a.root/'versions'/self.new).exists())

    def test_notice_uses_only_formal_signed_metadata(self):
        with tempfile.TemporaryDirectory() as tmp:
            official.notice_manifest(Path(tmp),self.new,self.old,self.target,'gh',client.verified_manifest)
            self.assertEqual(sorted(p.name for p in Path(tmp).iterdir()),['release.json','release.json.sigstore.json'])
        cmd=self.verify.call_args.args[0]
        self.assertIn('refs/tags/v1.1.0',cmd); self.assertIn(self.sha,cmd)
        self.assertEqual(self.verify.call_args.kwargs['timeout'],8)
        self.assertNotIn(self.prefix+self.name,self.calls); self.unchanged()

    def test_upgrade_then_offline_rollback(self):
        self.a.action = 'preflight'; self.apply(); self.assertFalse(self.calls)
        self.a.action = 'online'; self.apply()
        cmd = self.verify.call_args.args[0]
        self.assertEqual(cmd[cmd.index('--source-ref')+1], 'refs/tags/v1.1.0'); self.assertEqual(cmd[cmd.index('--source-digest')+1], self.sha)
        self.assertEqual(managed.active(self.a.root), [self.new,self.old]); self.calls.clear()
        self.a.action='rollback'; self.a.running=self.a.root/'versions'/self.new/managed.names(self.target)[0]; self.apply()
        self.assertEqual(managed.active(self.a.root), [self.old]); self.assertFalse(self.calls)

    def test_manifest_signature_and_commit_precede_archive(self):
        self.verify.side_effect = subprocess.CalledProcessError(1,'gh')
        with self.assertRaises(subprocess.CalledProcessError): self.apply()
        self.verify.side_effect = None; self.m['commit'] = 'c'*40
        with self.assertRaisesRegex(ValueError,'signed manifest'): self.apply()
        self.assertNotIn(self.prefix+self.name,self.calls); self.unchanged()

    def test_wrong_size_and_digest(self):
        for data, reason in [(self.payload[1:],'size'),(b'X'+self.payload[1:],'SHA-256')]:
            self.verify.reset_mock(); self.routes[self.prefix+self.name]=data
            with self.assertRaisesRegex(ValueError, reason): self.apply()
            self.unchanged()

    def test_ineligible_tag_or_missing_target(self):
        self.ref['ref']='refs/heads/main'
        with self.assertRaisesRegex(ValueError,'wrong official tag ref'): self.apply()
        self.ref['ref']='refs/tags/v1.1.0'; self.ref['object']=dict(type='commit',sha=self.sha)
        self.assertEqual(official.tag_commit(official.OfficialHTTP().get,'v1.1.0','v1.1.0'),self.sha)
        for flag in ('draft','prerelease'):
            self.release[flag]=True
            with self.assertRaisesRegex(ValueError,'ineligible'): self.apply()
            self.release[flag]=False
        self.release['assets'].pop()
        with self.assertRaisesRegex(ValueError,'missing or ambiguous'): self.apply()
        self.verify.assert_not_called(); self.unchanged()

    def test_transport_error_and_no_network_on_invalid_install(self):
        self.opener.open.side_effect=HTTPError('private',429,'private',{},None)
        with self.assertRaisesRegex(official.OfficialUnavailable,'HTTP 429'): self.apply()
        self.opener.open.reset_mock()
        self.a.running=self.work/'acf'
        with self.assertRaisesRegex(ValueError,'active managed'): self.apply()
        self.a.rehearsal=True
        with self.assertRaises(ValueError): self.apply()
        self.opener.open.assert_not_called(); self.unchanged()

    def test_redirect_and_stream_limits(self):
        handler=official.AssetRedirect()
        good='https://release-assets.githubusercontent.com/path?temporary=secret'
        for start,end in [(official.API,good),(self.prefix,'http://release-assets.githubusercontent.com/x'),
                          (self.prefix,'https://objects.githubusercontent.com.example/x'),(good,good),
                          (self.prefix,'https://user@objects.githubusercontent.com/x')]:
            with self.assertRaises(ValueError): handler.redirect_request(Request(start),None,302,'',{},end)
        self.assertEqual(handler.redirect_request(Request(self.prefix),None,302,'',{},good).full_url,good)
        for data,reason in [(b'12345','exceeded'),(b'123','truncated')]:
            resp=Response(data); resp.headers={}; self.opener.open.side_effect=None; self.opener.open.return_value=resp
            with self.assertRaisesRegex(ValueError,reason): official.OfficialHTTP().get(self.prefix,4,self.work/reason,exact=True)
