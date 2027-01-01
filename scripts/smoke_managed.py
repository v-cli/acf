"""Native post-attestation rehearsal using only a separately built, trusted bootstrap."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import sys
from types import SimpleNamespace
from unittest.mock import patch

from rehearse_next import next_version
from smoke_memory import MemorySmoke
import release
import verify_release
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/'src'))
import official


def reject_main_for_online(nxt, version, current, sha):
    # Only replay transport. Verify the real Sigstore bundle with the production tag policy.
    target = 'x86_64-pc-windows-msvc' if os.name == 'nt' else 'x86_64-unknown-linux-gnu'
    tag = 'v' + version
    archive = f'acf-{version}-{target}' + verify_release.TARGETS[target][1]
    meta = ['release.json', 'release.json.sigstore.json']
    fetched = []
    def replay(url, limit, dest=None):
        if url == f'{official.API}/releases/tags/{tag}':
            return dict(tag_name=tag,draft=False,prerelease='-' in version.split('+')[0],assets=[dict(name=n,state='uploaded') for n in [*meta,archive]])
        if url == f'{official.API}/git/ref/tags/{tag}':
            return dict(ref='refs/tags/'+tag,object=dict(type='commit',sha=sha))
        name = url.rsplit('/',1)[1]; assert name in meta and dest.name == name
        fetched.append(name); shutil.copyfile(nxt/name,dest)
    with tempfile.TemporaryDirectory() as tmp, patch.object(official,'OfficialHTTP') as http:
        http.return_value.get.side_effect = replay
        try:
            official.official_snapshot(SimpleNamespace(version=version,gh='gh'),Path(tmp),target,current,verify_release.verify)
        except subprocess.CalledProcessError:
            pass
        else:
            raise AssertionError('online verifier accepted a main signature')
        assert fetched == meta
    # The notice verifier is a different entry point: no archive callback or activation code.
    fetched.clear()
    with tempfile.TemporaryDirectory() as tmp, patch.object(official,'OfficialHTTP') as http:
        http.return_value.get.side_effect = replay
        try:
            official.notice_manifest(Path(tmp),version,current,target,'gh',verify_release.verified_manifest)
        except subprocess.CalledProcessError:
            pass
        else:
            raise AssertionError('notice verifier accepted a main signature')
        assert fetched == meta


def exercise():
    old = release.version()
    sha = subprocess.check_output(['git', 'rev-parse', 'HEAD'], text=True).strip()
    pilot = os.environ['GITHUB_EVENT_NAME'] == 'workflow_dispatch'
    policy = ['--rehearsal'] if pilot else []
    name = 'acf.exe' if os.name == 'nt' else 'acf'
    trusted = Path('target/debug', name).resolve()
    base, nxt = [Path(p).resolve() for p in ('base', 'next')]
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp).resolve()
        root, project = work/'owned ACF', work/'project'
        project.mkdir()
        (project/'README.md').write_bytes(b'untouched')
        env = dict(os.environ, ACF_DATA_HOME=str(work/'data'), ACF_CACHE_HOME=str(work/'cache'))
        verifier_home = work/'verifier home'
        verifier_home.mkdir()
        def call(tool, args, success=True, code=None, fixture=None):
            cwd, command_env = project, env
            if fixture is not None:
                cwd = fixture.project
                # Keep the same explicit ACF data/cache roots and project cwd, but
                # do not give verifiers the HOME reserved for read-only probes.
                verifier_cache = str(work/'verifier cache')
                command_env = dict(fixture.env, PATH=env['PATH'], HOME=str(verifier_home),
                                   USERPROFILE=str(verifier_home), XDG_CACHE_HOME=verifier_cache,
                                   LOCALAPPDATA=verifier_cache, GH_CONFIG_DIR=str(work/'verifier config'))
            p = subprocess.run([str(tool), '--json', *map(str, args)], cwd=cwd, env=command_env,
                               capture_output=True, text=True, timeout=140)
            if (p.returncode == 0) != success or p.stderr:
                raise RuntimeError(f'{args[:2]}: unexpected status/output: {p.returncode}, {p.stdout}, {p.stderr}')
            r = json.loads(p.stdout)
            assert r['ok'] == success
            if code:
                assert r['error']['code'] == code, r
            return r
        install = ['update','--install-root',root,'--from',base,'--to',old,'--commit',sha,'--yes']
        if pilot:
            call(trusted, install, False)
            assert not root.exists()
        call(trusted, install + policy)
        call(trusted, install + policy, False)
        tool = root/'bin'/name
        original_launcher = hashlib.sha256(tool.read_bytes()).hexdigest()
        assert call(tool, ['version'])['data']['version'] == old
        assert call(tool, ['capabilities'])['data']['networkByDefault'] is False
        rollback = ['update','--rollback','--yes',*policy]
        call(tool, rollback, False)
        call(trusted, rollback, False, 'unmanaged_install')
        if pilot:
            new = next_version(old)
            result = call(tool, ['update','--online','--yes'], False)
            assert 'signature policy' in result['error']['message'], result
            reject_main_for_online(nxt, new, old, sha)
            upgrade = ['update','--from',nxt,'--to',new,'--commit',sha,'--yes']
            call(tool, upgrade, False)  # rehearsal receipt is not a tag-install receipt
            wrong = upgrade.copy(); wrong[wrong.index(sha)] = '0'*40
            call(tool, wrong + policy, False)
            bad = work/'bad'; bad.mkdir()
            for f in ['release.json','release.json.sigstore.json']:
                shutil.copyfile(nxt/f, bad/f)
            zip_name = next(nxt.glob('*.zip' if os.name == 'nt' else '*.tar.gz')).name
            shutil.copyfile(nxt/zip_name, bad/zip_name)
            with (bad/zip_name).open('r+b') as f:
                byte = f.read(1); f.seek(0); f.write(bytes([byte[0]^1]))
            tampered = upgrade.copy(); tampered[tampered.index(nxt)] = bad
            result = call(tool, tampered + policy, False)
            assert 'wrong SHA-256' in result['error']['message'], result
            assert call(tool,['version'])['data']['version'] == old
            assert not (root/'versions'/new).exists()
            fixture = MemorySmoke(work)
            fixture.seed(tool)
            call(tool, upgrade + policy, fixture=fixture)
            assert call(tool,['version'])['data']['version'] == new
            fixture.check(tool)
            # Stale direct invocations cannot switch even a valid root.
            call(root/'versions'/old/name, rollback, False)
            call(tool, rollback, fixture=fixture)
            assert call(tool,['version'])['data']['version'] == old
            fixture.check(tool)
            fixture.revoke(tool)
            call(tool, rollback, False)
        assert hashlib.sha256(tool.read_bytes()).hexdigest() == original_launcher
        assert list(project.iterdir()) == [project/'README.md'] and (project/'README.md').read_bytes() == b'untouched'
        assert not (work/'data').exists() and not (work/'cache').exists()
        print('Verified managed ACF bootstrap' + (', signed upgrade and offline rollback' if pilot else ''))


if __name__ == '__main__':
    exercise()
