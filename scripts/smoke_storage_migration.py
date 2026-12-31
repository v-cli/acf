"""Offline managed-upgrade/migration smoke. Fixtures stub gh, not production provenance."""
import io
import json
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from unittest.mock import patch

import release


with tempfile.TemporaryDirectory(prefix='acf-migration-smoke-') as tmp:
    work = Path(tmp).resolve()
    binary = Path(sys.argv[1]).resolve()
    project = work / 'project'
    project.mkdir()
    tools = work / 'tools'
    tools.mkdir()
    gh = tools / 'gh'
    gh.write_text('#!/bin/sh\ntest "$1 $2" = "attestation verify" && test "$FIXTURE_REJECT" = "0"\n')
    gh.chmod(0o700)
    (tools / 'python3').symlink_to(Path(sys.executable).resolve())
    env = dict(HOME=str(work), PATH=str(tools), FIXTURE_REJECT='0', CI='1')
    commit = 'a' * 40
    target = 'x86_64-unknown-linux-gnu'

    def call(tool, *args, ok=True, extra=None):
        p = subprocess.run([str(tool), '--json', *map(str, args)], cwd=project,
                           env=env | (extra or {}), text=True, capture_output=True, timeout=30)
        result = json.loads(p.stdout)
        assert (p.returncode == 0) == ok and result['ok'] == ok, (args, p, result)
        return result['data' if ok else 'error']

    def bundle(version, content):
        folder = work / version
        folder.mkdir()
        with patch.object(release, 'DIST', folder):
            with tarfile.open(release.asset(target, version), 'w:gz') as tar:
                for name in ('acf', 'acf-launcher', 'README.md', 'LICENSE', 'install.sh'):
                    payload = content if name == 'acf' else b'fixture'
                    member = tarfile.TarInfo(name)
                    member.size = len(payload)
                    tar.addfile(member, io.BytesIO(payload))
            release.asset('x86_64-pc-windows-msvc', version).write_bytes(b'fixture')
            release.inventory(version, commit)
        (folder / 'release.json.sigstore.json').write_bytes(b'fixture')
        return folder

    original = call(binary, 'version')['version']
    next_version = '999.0.0'
    initial = bundle(original, binary.read_bytes())
    upgrade = bundle(next_version, f'#!/bin/sh\necho "acf {next_version}"\n'.encode())
    old_data = work / '.local/share/v-cli/acf'
    legacy = dict(ACF_DATA_HOME=str(old_data), ACF_CACHE_HOME=str(work/'old-cache'))
    (project/'README.md').write_text('legacy source')
    attach = ['node', 'attach', '--external', '--source', 'README.md']
    token = call(binary, *attach, extra=legacy)['preview_token']
    old_mount = call(binary, *attach, '--apply', token, '--yes', extra=legacy)['mount']
    call(binary, 'task', 'checkpoint', '--goal', 'Legacy checkpoint', '--yes', extra=legacy)

    install_root = work / 'install'
    installed = call(binary, 'update', '--from', initial, '--to', original, '--commit', commit,
                     '--install-root', install_root, '--yes')
    assert installed['user_resources']['status'] == 'ready', installed
    assert all((work/'.acf'/d).is_dir() for d in ('skills', 'mcp', 'extensions'))
    destination = work / '.acf/data'
    assert not destination.exists(), 'initial installation must not migrate legacy data'
    old_exe = install_root/'versions'/original/'acf'
    args = ['update', '--from', upgrade, '--to', next_version, '--commit', commit, '--yes', '--migrate-data']
    failure = call(old_exe, *args, ok=False, extra={'FIXTURE_REJECT': '1'})
    assert failure['code'] == 'managed_update_failed' and not destination.exists()
    assert (install_root/'active').read_text().strip() == original
    updated = call(old_exe, *args)
    assert updated['status'] == 'upgraded' and updated['data_migration']['status'] == 'migrated', updated
    assert (install_root/'active').read_text().splitlines() == [next_version, original]
    assert call(binary, 'status')['mount'] == old_mount
    assert call(binary, 'task', 'list')['items'] == call(binary, 'task', 'list', extra=legacy)['items']
    assert (old_data/'registry.sqlite').is_file() and not (work/'.acf/cache').exists()
    print('managed install resource setup, failed update isolation, and approved migration: OK')
