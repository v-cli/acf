#!/usr/bin/env python3
"""Linux installed-binary check: follow the actual `on` prompts outside the source tree."""
import errno
import json
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile
import time


def interact(binary, project, env, answers, expected_code=0):
    master, slave = pty.openpty()
    try:
        with subprocess.Popen([binary, 'on'], cwd=project, env=env, stdin=slave,
                              stdout=slave, stderr=slave) as proc:
            os.close(slave)
            deadline = time.monotonic() + 10
            output = b''
            offset = 0
            try:
                while True:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
                        raise AssertionError(f'Unexpected prompt or timeout: {output[-500:]}')
                    try:
                        part = os.read(master, 16384)
                    except OSError as exc:
                        if exc.errno == errno.EIO:
                            break
                        raise
                    if not part:
                        break
                    output += part
                    if answers and answers[0][0].encode() in output[offset:]:
                        offset = len(output)
                        answer = answers.pop(0)[1]
                        if callable(answer):
                            answer = answer()
                        os.write(master, (answer + '\n').encode())
                assert proc.wait(timeout=3) == expected_code, output[-500:]
                assert not answers, f'Prompt missing: {answers[0][0]}'
            finally:
                if proc.poll() is None:
                    proc.kill()
    finally:
        os.close(master)
    return output.decode().replace('\r\n', '\n')


def tree(root):
    return {p.relative_to(root): p.read_bytes() if p.is_file() else None for p in root.rglob('*')}


def check(binary, root, previous):
    project = root / 'workspace'
    project.mkdir()
    (project / 'README.md').write_text('Synthetic source for grant generation checks.\n')
    env = {**os.environ, 'HOME': str(root), 'ACF_DATA_HOME': str(root / 'data'),
           'ACF_CACHE_HOME': str(root / 'cache'), 'XDG_DATA_HOME': str(root / 'xdg')}

    def call(*args, cli=binary):
        result = json.loads(subprocess.check_output([cli, '--json', *args], cwd=project, env=env))
        assert result['ok'], result['error']
        return result['data']

    for cli in (previous, binary):
        paths = call('paths', cli=cli)
        assert paths['data'] == env['ACF_DATA_HOME'] and paths['cache'] == env['ACF_CACHE_HOME']
    call('init', '--yes', cli=previous)
    before = tree(root)
    assert call('on')['details']['change'] == 'unchanged'
    assert call('instructions', 'status')['policy'] == 'read-only'
    assert call('overview')['tasks']['state'] == 'empty'
    assert call('snapshot', 'review', 'overview')['state'] == 'missing'
    assert call('overview', '--write-view')['details']['change'] == 'create'
    assert tree(root) == before
    print('B0: active, read-only, empty, snapshot missing; preview wrote nothing')

    preview = 'Preview a local overview? [y/N] '
    apply = 'Create this exact snapshot? [y/N] '
    output = interact(binary, project, env, [(preview, 'n')])
    for line in ('Mount: active', 'Instructions: installed', 'Policy: read-only',
                 'Host events: unknown', 'Local overview: missing', 'acf overview --write-view --json'):
        assert line in output, line
    assert tree(root) == before
    output = interact(binary, project, env, [(preview, 'y'), (apply, '')])
    assert 'sync and backup' in output and tree(root) == before
    view = project / '.acf/local/overview.md'

    def concurrent_editor():
        view.parent.mkdir(mode=0o700)
        view.write_text('user-created')
        view.chmod(0o600)
        return 'y'

    output = interact(binary, project, env, [(preview, 'y'), (apply, concurrent_editor)], expected_code=3)
    assert 'stale_preview' in output and view.read_text() == 'user-created'
    view.unlink()
    view.parent.rmdir()
    assert tree(root) == before
    output = interact(binary, project, env, [(preview, 'yes'), (apply, 'yes')])
    assert view.read_text() in output and view.read_text().count('| Empty | 0 |') == 3
    assert view.stat().st_mode & 0o777 == 0o600
    assert view.parent.stat().st_mode & 0o777 == 0o700
    after = tree(root)
    assert after == {**before, view.parent.relative_to(root): None, view.relative_to(root): view.read_bytes()}
    stamp = view.stat().st_mtime_ns
    repeat = interact(binary, project, env, [])
    assert 'Local overview: intact' in repeat and 'acf overview --check-view --json' in repeat
    assert call('overview', '--check-view')['state'] == 'matches_counts'
    assert tree(root) == after and view.stat().st_mtime_ns == stamp
    print('B1-B4: discover, decline, review, exact approval, repeat: OK')

    call('task', 'checkpoint', '--goal', 'Synthetic drift fixture', '--yes')
    before_check = tree(root)
    assert call('snapshot', 'review', 'overview')['state'] == 'intact'
    comparison = call('overview', '--check-view')
    assert comparison['state'] == 'stale' and comparison['live']['tasks']['visible'] == 1
    assert tree(root) == before_check and view.stat().st_mtime_ns == stamp
    print('J6: intact but stale overview detected without refreshing: OK')

    fresh = root / 'fresh'
    fresh.mkdir()
    output = interact(binary, fresh, env, [('Apply this change? [y/N] ', 'y')])
    assert 'Mount: absent' in output and 'acf init --preview --json' in output
    assert not (fresh / '.acf').exists() and (fresh / 'AGENTS.md').exists()
    view.write_text('manual edit')
    before = tree(root)
    assert 'Local overview: unrecognized' in interact(binary, project, env, [])
    assert tree(root) == before
    print('A/C: no implicit mount or replacement: OK')

    def apply(*args, cli=binary):
        token = call(*args, cli=cli)['preview_token']
        return call(*args, '--apply', token, '--yes', cli=cli)

    prepare = ('overview', '--prepare-versions')
    publish = ('overview', '--write-version')
    latest = ('overview', '--latest-version')
    before = tree(root)
    assert call(*latest)['state'] == 'not_prepared'
    assert call(*prepare)['details']['change'] == 'install_tracking'
    assert tree(root) == before
    apply(*prepare)
    assert tree(project) == {k.relative_to('workspace'): v for k, v in before.items()
                              if k.parts[0] == 'workspace' and len(k.parts) > 1}
    first = apply(*publish)
    apply('view-auto', 'enable', '--after', 'tasks')
    assert call('view-auto', 'status')['state'] == 'active'
    initial = (project / first['path']).read_bytes()
    binding = call('overview', '--host-binding')
    old_preview = call(*publish)['preview_token']
    apply('node', 'attach', '--source', 'docs/', cli=previous)
    apply('node', 'attach', '--source', 'README.md', '--source', 'docs/', '--source', '.docs/', cli=previous)
    assert call('overview', '--host-binding') == binding
    assert call(*latest)['state'] == 'authorization_changed'
    assert call('view-auto', 'status')['state'] == 'authorization_changed'
    rejected = subprocess.run([binary, '--json', *publish, '--apply', old_preview, '--yes'],
                              cwd=project, env=env, capture_output=True)
    assert rejected.returncode == 3 and json.loads(rejected.stdout)['error']['code'] == 'stale_preview'
    second = apply(*publish)
    assert second['sequence'] == 2 and call(*latest)['sequence'] == 2
    apply('node', 'detach', cli=previous)
    apply('node', 'attach', '--source', 'README.md', '--source', 'docs/', '--source', '.docs/', cli=previous)
    assert call(*latest)['state'] == 'authorization_changed'
    assert (project / first['path']).read_bytes() == initial and view.read_text() == 'manual edit'
    print('J6: previous CLI writes advance the generation and never revive old publication approval: OK')


if __name__ == '__main__':
    binary = Path(sys.argv[1]).resolve(strict=True)
    previous = Path(sys.argv[2]).resolve(strict=True) if len(sys.argv) == 3 else binary
    with tempfile.TemporaryDirectory() as tmp:
        check(binary, Path(tmp), previous)
