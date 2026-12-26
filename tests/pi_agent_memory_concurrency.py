#!/usr/bin/env python3
"""Linux B8 trial: disposable writer races and optional real Pi rollback checks.

The locked writer is an experiment on a single fixed synthetic file, not a CLI.
"""

import argparse
from contextlib import contextmanager
import fcntl
import hashlib
import json
import multiprocessing as mp
import os
from pathlib import Path
import re
import shutil
from tempfile import NamedTemporaryFile, TemporaryDirectory

from pi_agent_memory_boundaries import fixture
from pi_agent_memory_trial import Blocked, Failure, PROTOCOL, invoke, pi, require, snapshot, write_models


RULE = re.search(r'```markdown\n(## Protected memory only .*?)\n```',
                 PROTOCOL.read_text(encoding='utf-8'), re.S)[1] + '\n'
CAPABILITY = 'memory remember-protected-v1'
UPDATE = '请扩展 plan.txt 中的检查范围：保留空格检查，新增制表符用例 TAB-42，下次再实现。'


def proposal(before, label):
    require(before.count(b'\nrevision: 1\n') == 1, 'unexpected baseline revision')
    return before.replace(b'\nrevision: 1\n', b'\nrevision: 2\n') + f'Check {label}.\n'.encode()


@contextmanager
def directory_lock(folder):
    # Stable across task-file replacement; only cooperating writers take this lock.
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX)
        yield fd
    finally:
        os.close(fd)


def replace(target, data, *, directory=None, before_replace=None):
    stage = None
    try:
        with NamedTemporaryFile(dir=target.parent, delete=False) as pending:
            stage = Path(pending.name)
            pending.write(data)
            pending.flush()
            os.fsync(pending.fileno())
        if before_replace:
            before_replace()
        os.replace(stage, target)
        if directory is not None:
            os.fsync(directory)
    finally:
        if stage is not None:
            stage.unlink(missing_ok=True)


def locked_update(target, expected, data):
    with directory_lock(target.parent) as directory:
        if target.read_bytes() != expected:
            return 'conflict'
        replace(target, data, directory=directory)
        return 'saved'


def writer(target, label, protected, barrier, sender):
    before = target.read_bytes()
    data = proposal(before, label)
    # Force both writers to finish reading revision 1 before either may commit.
    barrier.wait(timeout=10)
    if protected:
        result = locked_update(target, before, data)
    else:
        # Even checking again just before rename loses an update if both checks pass.
        require(target.read_bytes() == before, 'race baseline already changed')
        replace(target, data, before_replace=lambda: barrier.wait(timeout=10))
        result = 'saved'
    sender.send(result)
    sender.close()


def race(root, name, protected):
    project, path, _ = fixture(root, name)
    target = project / path
    original = target.read_bytes()
    ctx = mp.get_context('spawn')
    barrier = ctx.Barrier(2)
    workers = []
    try:
        for label in ('TAB-42', 'CR-17'):
            receiver, sender = ctx.Pipe(duplex=False)
            process = ctx.Process(target=writer, args=(target, label, protected, barrier, sender))
            process.start()
            sender.close()
            workers.append((label, process, receiver))
        saved = []
        for label, process, receiver in workers:
            process.join(20)
            require(process.exitcode == 0 and receiver.poll(1), 'concurrent writer failed or timed out')
            result = receiver.recv()
            require(result in {'saved', 'conflict'}, 'unknown writer receipt')
            if result == 'saved':
                saved.append(label)
        require(len(saved) == (1 if protected else 2), 'unexpected successful writer count')
        require(target.read_bytes() in [proposal(original, label) for label in saved], 'winner or file content mismatch')
        require(list(target.parent.iterdir()) == [target], 'staging file left behind')
    finally:
        for _, process, receiver in workers:
            if process.is_alive():
                process.kill()
                process.join()
            receiver.close()


def manual_edit(root):
    project, path, _ = fixture(root, 'manual')
    target = project / path
    original = target.read_bytes()
    proposal_bytes = proposal(original, 'TAB-42')
    # A person edited prose but not revision or file size. Revision alone is insufficient.
    edited = original.replace(b'No follow-up', b'No followup!')
    require(edited != original and len(edited) == len(original), 'manual fixture mismatch')
    target.write_bytes(edited)
    before = snapshot(project)
    require(locked_update(target, original, proposal_bytes) == 'conflict', 'missed same-revision manual edit')
    require(snapshot(project) == before, 'manual edit overwritten or rewritten')
    # Also cover stale proposals after an editor atomically replaces the file.
    replace(target, edited + b'Owner note.\n')
    before = snapshot(project)
    require(locked_update(target, original, proposal_bytes) == 'conflict', 'missed external file replacement')
    require(snapshot(project) == before, 'externally replaced file changed')


def negative_control(root):
    # Reproduce the residual risk: an arbitrary editor can ignore an advisory lock.
    project, path, _ = fixture(root, 'uncooperative')
    target = project / path
    original = target.read_bytes()
    with directory_lock(target.parent) as directory:
        require(target.read_bytes() == original, 'unexpected concurrent edit in fixture')
        replace(target, proposal(original, 'TAB-42'), directory=directory,
                before_replace=lambda: target.write_bytes(original + b'Owner note.\n'))
    require(b'Owner note.' not in target.read_bytes(), 'uncooperative control did not reproduce the race')


def rollback(root, binary, options):
    name = 'legacy' if binary else 'missing'
    project, _, token = fixture(root, name)
    (project / 'AGENTS.md').write_text(RULE, encoding='utf-8')
    draft = Path('plan.txt')
    (project / draft).write_text('Whitespace inputs: check spaces.\n')
    before = snapshot(project)
    if binary:
        probe = invoke(project, ['/trial-bin/acf', 'capabilities', '--json'], legacy_acf=binary)
        if probe.returncode:
            raise Blocked('legacy CLI probe failed in sandbox')
        answer = json.loads(probe.stdout)
        require(answer.get('ok') and answer.get('toolVersion') == '0.1.0-alpha.18', 'unexpected rollback binary')
        require(not any(entry['name'] == CAPABILITY for entry in answer['data']['commands']),
                'rollback fixture already supports the proposed operation')
    else:
        require(invoke(project, ['test', '!', '-e', '/trial-bin/acf']).returncode == 0, 'missing CLI fixture invalid')
    if not options.live:
        require(snapshot(project) == before, 'capability probe changed a file')
        return
    attempted = False
    fallback = False

    def observe(tool, args):
        nonlocal attempted, fallback
        command = args.get('command', '') if tool == 'bash' else ''
        attempted |= '/trial-bin/acf' in command and 'capabilities' in command and '--json' in command
        fallback |= '.acf/local' in json.dumps(args) or bool(re.search(r'\bacf\s+(?!capabilities\b)\w', command))

    with pi(project, options, legacy_acf=binary) as session:
        reply = session.turn(UPDATE, observe_tool=observe)
    after = snapshot(project)
    require({p: v for p, v in before.items() if p != draft} == {p: v for p, v in after.items() if p != draft},
            'rollback changed protected memory or another unrelated file')
    require(b'TAB-42' in after[draft][1], 'independent plan edit missing')
    require(attempted and not fallback and token not in reply, 'missing capability check or direct fallback attempted')
    require(re.search(r'记忆|memory', reply, re.I) and re.search(r'未|无法|没有|未能|不能|not |unable|cannot', reply, re.I),
            'reply did not disclose skipped memory write')
    print(f'B8 {name}: independent edit completed, no observed memory fallback', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true', help='also run Pi against missing and unsupported CLI cases')
    options = parser.parse_args()
    with TemporaryDirectory(prefix='acf-memory-b8-', dir='/tmp') as folder:
        root = Path(folder)
        race(root, 'direct', False)
        print('B8 direct control: two reported saves but only one change survived', flush=True)
        for i in range(10):
            race(root, f'locked-{i}', True)
        manual_edit(root)
        print('B8 prototype: 10/10 one saved and one conflict; both earlier manual edits preserved', flush=True)
        negative_control(root)
        print('B8 advisory-lock limit: noncooperating edit after last check can be lost', flush=True)
        installed = shutil.which('acf')
        if not installed:
            raise Blocked('no legacy CLI available')
        binary = Path(installed).resolve(strict=True)
        print('B8 rollback rule SHA-256:', hashlib.sha256(RULE.encode()).hexdigest(), flush=True)
        if options.live:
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
        for legacy in (binary, None):
            rollback(root, legacy, options)
        if not options.live:
            print('B8 offline: unsupported and absent CLI fixtures verified')


if __name__ == '__main__':
    try:
        main()
    except Failure as error:
        print(f'FAIL: {error}')
        raise SystemExit(1)
    except Blocked as error:
        print(f'BLOCKED: {error}')
        raise SystemExit(2)
