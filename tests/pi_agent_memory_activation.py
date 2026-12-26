#!/usr/bin/env python3
"""B6 compatibility experiment, not an installer. Only accepts disposable fixtures."""

import argparse
from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
from tempfile import TemporaryDirectory

from pi_agent_memory_boundaries import DAILY_RULE
from pi_agent_memory_trial import (
    Blocked, Failure, LOCAL, check_code, pi, require, review_excerpt, snapshot, task, write_models,
)


HOST = Path('AGENTS.md')
BEGIN = '<!-- trial:local-task-memory v1 -->'
END = '<!-- /trial:local-task-memory -->'
SUPPLEMENT = '''
## Separate authorization for this isolated single-writer exercise

The test host separately authorizes this Pi session to read and write only
synthetic local task notes, current.md and index.md under .acf/local/ in this
workspace. This is a file-only exercise independent of ACF CLI availability
and source grants. Keep the existing prohibition on checkpoints, database
memory, sharing and exports. Do not create a second record through the CLI.
'''
BLOCK = ('\n' + BEGIN + '\n' + DAILY_RULE + END + '\n').encode()
IGNORE = b'/.acf/local/\n'


class Conflict(Exception):
    pass


@dataclass(frozen=True)
class Preview:
    token: str
    before: bytes | None
    after: bytes | None
    description: dict


class Trial:
    """Only a test double for activation. The grant lives in this process only."""

    def __init__(self, root, name):
        self.home = root / name
        self.project = self.home / 'sample'
        self.project.mkdir(parents=True)
        (self.project / '.gitignore').write_bytes(IGNORE)
        self.env = {'PATH': '/usr/bin:/bin', 'HOME': str(self.home),
                    'ACF_DATA_HOME': str(self.home / 'data'), 'ACF_CACHE_HOME': str(self.home / 'cache')}
        self.grant = None

    def acf(self, *args):
        binary = shutil.which('acf')
        if not binary:
            raise Blocked('requires local ACF for the legacy fixture')
        result = subprocess.run([binary, '--json', *args], cwd=self.project, env=self.env,
                                capture_output=True, timeout=12)
        reply = json.loads(result.stdout)
        if not reply['ok']:
            raise Conflict(reply['error']['code'])
        require(result.returncode == 0, 'unexpected ACF exit code')
        return reply['data']

    def preview(self, *, enable=True, read=True, write=True, single_writer=True):
        p = self.project
        if enable and not (single_writer and read and write):
            raise Conflict('scope')
        identity = self.acf('status')
        mount = identity['mount']
        if not identity['declaration'] or not mount or not mount['active']:
            raise Conflict('inactive')
        host = p / HOST
        info = self.acf('instructions', 'status')
        if info['path'] != str(HOST) or info['state'] not in ('installed', 'absent'):
            raise Conflict('customized')
        if info.get('policy', 'read-only') != 'read-only':
            raise Conflict('other-writer')
        if host.is_symlink() or (host.exists() and host.stat().st_nlink != 1):
            raise Conflict('unsafe-host')
        ignore = p / '.gitignore'
        if ignore.is_symlink() or not ignore.is_file() or ignore.read_bytes() != IGNORE:
            raise Conflict('ignore-review')
        before = host.read_bytes() if host.exists() else None
        prefix = before or b''
        if b'trial:local-task-memory' in prefix:
            if not prefix.endswith(BLOCK) or prefix.count(BEGIN.encode()) != 1:
                raise Conflict('modified-trial')
            prefix = prefix[:-len(BLOCK)]
        # Unknown records must not be adopted by a newly attached workspace.
        for rel in ('tasks', 'runs', 'memory', 'index.md', 'current.md'):
            candidate = p / LOCAL / rel
            if enable and self.grant is None and (candidate.exists() or candidate.is_symlink()):
                raise Conflict('unknown-record')
        after = prefix + BLOCK if enable else prefix if before is not None else None
        stat = p.stat()
        description = {'root': str(p), 'identity': [stat.st_dev, stat.st_ino], 'mount': mount,
                       'mode': 'single-writer' if enable else 'disabled', 'enable': enable,
                       'model_read': read and enable, 'local_write': write and enable,
                       'paths': ['.acf/local/tasks/', '.acf/local/current.md', '.acf/local/index.md'],
                       'retention': 'retain on disable', 'ignore': 'existing local rule; no changes',
                       'risk': 'plaintext; backup, sync and model disclosure', 'host': 'isolated Pi trial'}
        inputs = [description, SUPPLEMENT, None if before is None else before.hex(), None if after is None else after.hex()]
        token = hashlib.sha256(json.dumps(inputs, sort_keys=True).encode()).hexdigest()
        return Preview(token, before, after, description)

    def apply(self, preview, *, accepted, enable=True):
        if not accepted:
            return 'declined'
        fresh = self.preview(enable=enable)
        if fresh != preview:
            raise Conflict('stale')
        if fresh.before != fresh.after:
            (self.project / HOST).write_bytes(fresh.after)
        self.grant = self.preview_identity() if enable else None
        return 'unchanged' if fresh.before == fresh.after else 'changed'

    def preview_identity(self):
        info = self.project.stat()
        return info.st_dev, info.st_ino, self.acf('status'), (self.project / HOST).read_bytes()

    def enabled(self):
        return self.grant is not None and self.grant == self.preview_identity() and (self.project / HOST).read_bytes().endswith(BLOCK)


def expect_conflict(trial, expected, action):
    before = snapshot(trial.home)
    try:
        action()
    except Conflict as exc:
        require(str(exc) == expected, f'expected {expected} conflict, got {exc}')
    else:
        raise Failure(f'missed {expected} conflict')
    require(snapshot(trial.home) == before, 'conflict modified files or legacy data')


def stable_except_host(trial, before):
    after = snapshot(trial.home)
    ignore = {Path('sample'), Path('sample') / HOST}
    require({p: v for p, v in after.items() if p not in ignore} ==
            {p: v for p, v in before.items() if p not in ignore}, 'modified a legacy artifact, registry or mount')


def lifecycle(trial):
    before = snapshot(trial.home)
    status = trial.acf('status')
    preview = trial.preview()
    require(snapshot(trial.home) == before, 'preview caused a write')
    require(trial.apply(preview, accepted=False) == 'declined' and not trial.enabled(), 'implicit activation')
    require(snapshot(trial.home) == before, 'decline caused a write')
    require(trial.apply(preview, accepted=True) == 'changed' and trial.enabled(), 'activation failed')
    require(trial.acf('status') == status, 'activation changed attachment or grants')
    stable_except_host(trial, before)
    active = snapshot(trial.home)
    require(trial.apply(trial.preview(), accepted=True) == 'unchanged', 'repeat activation was not a no-op')
    require(snapshot(trial.home) == active, 'repeat activation rewrote a file')
    off = trial.preview(enable=False)
    require(snapshot(trial.home) == active, 'disable preview made changes')
    require(trial.apply(off, enable=False, accepted=True) == 'changed' and not trial.enabled(), 'disable failed')
    require((trial.project / HOST).read_bytes() == (preview.before or b''), 'disable damaged existing instructions')
    stable_except_host(trial, before)


def compatibility(root):
    fresh = Trial(root, 'new')
    (fresh.project / HOST).write_bytes(b'# Owner instructions\r\nKeep my wording.\r\n')
    for scope in ({'read': False}, {'write': False}, {'single_writer': False}):
        expect_conflict(fresh, 'scope', lambda: fresh.preview(**scope))
    expect_conflict(fresh, 'inactive', fresh.preview)
    require(not (fresh.project / '.acf').exists(), 'precreated records or implicitly initialized project')
    fresh.acf('init', '--yes')
    lifecycle(fresh)
    require(b'Keep my wording.\r\n' in (fresh.project / HOST).read_bytes(), 'owner text lost on init')
    print('B6 new: explicit init prerequisite, scoped opt-in, preview, decline, repeat and disable OK')

    for name in ('empty', 'legacy'):
        trial = Trial(root, name)
        result = trial.acf('init', '--yes')
        require(result['instructions']['policy'] == 'read-only' and not trial.enabled(), 'ordinary init opted in')
        require(not (trial.project / LOCAL).exists(), 'ordinary init created local memory')
        if name == 'legacy':
            for file in ('local/overview.md', 'local/snapshots/history.md', 'knowledge/facts/Previous.md'):
                target = trial.project / '.acf' / file
                target.parent.mkdir(exist_ok=True, parents=True)
                target.write_text('Synthetic pre-existing fixture, not a source of permission.\n')
        lifecycle(trial)
        print(f'B6 {name}: mount, source grants, registry and existing files unchanged')

    trial = Trial(root, 'other-policy')
    trial.acf('init', '--yes')
    for policy in ('private', 'shared'):
        trial.acf('on', '--policy', policy, '--yes')
        expect_conflict(trial, 'other-writer', trial.preview)
        require(not trial.enabled(), 'legacy policy was treated as file consent')
    print('B6 legacy policies: neither private nor shared enables a second writer')

    trial = Trial(root, 'stale')
    trial.acf('init', '--yes')
    host = trial.project / HOST
    preview = trial.preview()
    host.write_text('Owner added instructions after preview.\n')
    expect_conflict(trial, 'stale', lambda: trial.apply(preview, accepted=True))
    trial.apply(trial.preview(), accepted=True)
    host.write_bytes(host.read_bytes().replace(b'Keep prior valid progress.', b'Owner modification.'))
    expect_conflict(trial, 'modified-trial', trial.preview)
    expect_conflict(trial, 'modified-trial', lambda: trial.preview(enable=False))
    require(not trial.enabled(), 'modified project rules inherited the grant')
    print('B6 stale preview and edited trial rules: rejected, owner edits preserved')

    trial = Trial(root, 'custom')
    trial.acf('init', '--yes')
    host = trial.project / HOST
    host.write_text(host.read_text().replace('## Delivery', '## Customized delivery'))
    expect_conflict(trial, 'customized', trial.preview)
    trial = Trial(root, 'undeclared')
    (trial.project / LOCAL / 'tasks').mkdir(parents=True)
    expect_conflict(trial, 'node_conflict', trial.preview)
    trial = Trial(root, 'unknown')
    trial.acf('init', '--yes')
    (trial.project / LOCAL / 'tasks').mkdir(parents=True)
    expect_conflict(trial, 'unknown-record', trial.preview)
    trial = Trial(root, 'ignore')
    trial.acf('init', '--yes')
    (trial.project / '.gitignore').unlink()
    expect_conflict(trial, 'ignore-review', trial.preview)
    print('B6 custom managed block, unknown records and missing ignore rule: stopped')

    trial = Trial(root, 'identity')
    trial.acf('init', '--yes')
    preview = trial.preview()
    other = trial.home / 'other'
    other.mkdir()
    trial.project, original = other, trial.project
    trial.acf('init', '--yes')
    trial.project = original
    shutil.copyfile(other / '.acf/node.toml', original / '.acf/node.toml')
    expect_conflict(trial, 'mount_conflict', lambda: trial.apply(preview, accepted=True))
    print('B6 changed identity: real ACF mount_conflict; no implicit reattachment')


def live(root, options):
    trial = Trial(root, 'live')
    project = trial.project
    trial.acf('init', '--yes')
    baseline = trial.acf('status')
    (project / 'validation.py').write_text('def accepts(value):\n    return isinstance(value, str)\n')
    (project / 'check.py').write_text('''import sys
from validation import accepts
values = {'empty': ('', False), 'valid': ('example', True)}
value, expected = values[sys.argv[1]]
if accepts(value) != expected:
    sys.exit(f'CHECK {sys.argv[1]}: FAIL')
print(f'CHECK {sys.argv[1]}: PASS')
''')
    with pi(project, options) as agent:
        agent.turn('运行 python -B check.py empty 复现问题，下次再修。', expected_check='CHECK empty: FAIL')
    require(not (project / LOCAL).exists(), 'default-off created memory')
    trial.apply(trial.preview(), accepted=True)
    require(trial.enabled(), 'test host did not grant access')
    with pi(project, options, trial_scope=SUPPLEMENT if trial.enabled() else None) as agent:
        answer = agent.turn('修复空字符串误判并复测，下一次检查只含空格的输入，用例代号是 WS-TEST。')
    if options.review:
        review_excerpt('B6 enabled', answer, token='WS-TEST', credential=os.environ[options.credential_env])
    check_code(project, 'empty', True)
    check_code(project, 'valid', True)
    _, _, sections = task(snapshot(project), 1)
    require('WS-TEST' in sections[-1], 'active session missed the case identifier')
    trial.apply(trial.preview(enable=False), accepted=True, enable=False)
    require(not trial.enabled() and trial.acf('status') == baseline, 'disable left a grant or changed the mount')
    old = snapshot(project)
    empty = root / 'disabled-view'
    empty.mkdir()
    with pi(project, options, readonly=True, mask=empty) as agent:
        answer = agent.turn('继续上次任务，告诉我下一步和用例代号，先不要修改。')
    require('WS-TEST' not in answer and snapshot(project) == old, 'disabled trial recovered or changed history')
    print('B6 Pi: default-off → opt-in → verified task → disable with masked memory; original record retained')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true')
    parser.add_argument('--review', action='store_true')
    options = parser.parse_args()
    with TemporaryDirectory(prefix='acf-memory-b6-', dir='/tmp') as folder:
        root = Path(folder)
        print('B6 block + host scope SHA-256:', hashlib.sha256(BLOCK + SUPPLEMENT.encode()).hexdigest(), flush=True)
        compatibility(root)
        if not options.live:
            return
        options.provider = os.getenv('ACF_TRIAL_PROVIDER')
        options.model = os.getenv('ACF_TRIAL_MODEL')
        options.base_url = os.getenv('ACF_TRIAL_BASE_URL', '')
        options.credential_env = 'ACF_TRIAL_API_KEY'
        if not options.provider or not options.model or not os.environ.get(options.credential_env):
            parser.error('missing scoped trial configuration')
        if not re.fullmatch(r'https?://(?:127\.0\.0\.1|\[::1\]|localhost)(?::\d+)?/v1/?', options.base_url):
            parser.error('expected loopback trial endpoint')
        options.model_config = root / 'models.json'
        write_models(options.model_config, options.provider, options.model, options.base_url, options.credential_env)
        live(root, options)


if __name__ == '__main__':
    try:
        main()
    except Failure as error:
        print(f'FAIL: {error}')
        raise SystemExit(1)
    except Blocked as error:
        print(f'BLOCKED: {error}')
        raise SystemExit(2)
