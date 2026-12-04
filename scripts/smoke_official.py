"""Install an anonymous official package and test the published update path."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace

import verify_release

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'src'))
import managed
import official


def smoke(base, base_commit, next_version, next_commit):
    target = managed.host()
    name = verify_release.TARGETS[target][0]
    env = dict(os.environ)  # Only gh provenance verification may use its token.
    remote = official.OfficialHTTP().get
    for version, commit in [(base, base_commit), (next_version, next_commit)]:
        if version is not None:
            managed.precedence(version)
            tag = 'v' + version
            assert official.tag_commit(remote, tag, tag) == commit
    with tempfile.TemporaryDirectory(prefix='acf official ') as tmp:
        work = Path(tmp).resolve()
        bundle, boot, project = (work / p for p in ('bundle', 'bootstrap', 'project'))
        for directory in (bundle, boot, project):
            directory.mkdir()
        marker = project / 'VERSION'
        marker.write_bytes(b'unchanged')
        env.update(ACF_DATA_HOME=str(work / 'data'), ACF_CACHE_HOME=str(work / 'cache'))
        args = SimpleNamespace(version=base, gh='gh')
        archive = official.official_snapshot(args, bundle, target, base, verify_release.verify)
        managed.extract(archive, boot, target)
        bootstrap = boot / name
        root = work / 'installed'
        exe = root / 'bin' / name

        def call(tool, *args, overrides=None):
            p = subprocess.run([str(tool), '--json', *map(str, args)], cwd=project,
                               env=overrides or env, capture_output=True, encoding='utf-8', timeout=240)
            assert p.returncode == 0 and not p.stderr, (p.returncode, p.stdout, p.stderr)
            out = json.loads(p.stdout)
            assert out['ok'], out
            return out['data']

        def check_version(version):
            assert call(exe, 'version')['version'] == version
            assert call(exe, 'capabilities')['networkByDefault'] is False

        assert call(bootstrap, 'update', '--install-root', root, '--from', bundle, '--to', base,
                    '--commit', base_commit, '--yes')['status'] == 'installed'
        check_version(base)
        start = (root / 'active').read_bytes()
        launcher = managed.digest(exe)
        if next_version is not None:
            result = call(exe, 'update', '--check')
            assert result['status'] == 'updateAvailable' and result['latest'] == next_version, result
            assert (root / 'active').read_bytes() == start
            result = call(exe, 'update', '--online', '--yes')
            assert result['status'] == 'upgraded' and result['installed'], result
            check_version(next_version)
        active = (root / 'active').read_bytes()
        result = call(exe, 'update', '--online', '--yes')
        assert result['status'] == 'upToDate' and not result['installed'], result
        assert (root / 'active').read_bytes() == active
        if next_version is not None:
            python = Path(sys.executable).resolve()
            path = python.parent
            if os.name != 'nt':
                path = work / 'python-only'
                path.mkdir()
                (path / 'python3').symlink_to(python)
            offline = dict(env, PATH=str(path))
            offline.pop('GH_TOKEN', None)
            offline.pop('GITHUB_TOKEN', None)
            assert not shutil.which('gh', path=offline['PATH'])
            assert call(exe, 'update', '--rollback', '--yes', overrides=offline)['status'] == 'rolledBack'
            check_version(base)
            assert (root / 'active').read_bytes() == start
        assert managed.digest(exe) == launcher
        assert list(project.iterdir()) == [marker] and marker.read_bytes() == b'unchanged'
        assert not (work / 'data').exists() and not (work / 'cache').exists()
    print(f'{target}: {base}' + (f' -> {next_version} -> {base}' if next_version else ' baseline accepted'))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--base', required=True)
    parser.add_argument('--base-commit', required=True)
    parser.add_argument('--next')
    parser.add_argument('--next-commit')
    args = parser.parse_args()
    if bool(args.next) != bool(args.next_commit):
        parser.error('--next and --next-commit must be supplied together')
    smoke(args.base, args.base_commit, args.next, args.next_commit)
