#!/usr/bin/env python3
"""Linux/glibc private commit and projection fault checks; no product hooks or DB edits."""
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import uuid
from contextlib import contextmanager


LATEST = ('overview', '--latest-version')
PUBLISH = ('overview', '--write-version')
STOP = ('view-auto', 'stop')
STATUS = ('view-auto', 'status')
SECRET = 'Synthetic private goal 私有哨兵'


def decode(code, stdout, stderr, expected=0):
    result = json.loads(stdout)
    assert code == expected and result['ok'] == (expected == 0), (result, stderr, code)
    return result['data'] if expected == 0 else result['error']


def wait_stopped(proc):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise AssertionError(f'CLI exited before fault point: {proc.communicate()}')
        pid, status = os.waitpid(proc.pid, os.WNOHANG | os.WUNTRACED)
        if pid and os.WIFSTOPPED(status):
            assert os.WSTOPSIG(status) == signal.SIGSTOP
            return
        if pid:
            proc.returncode = os.waitstatus_to_exitcode(status)
            raise AssertionError(f'CLI exited before fault point: {proc.communicate()}')
        time.sleep(0.01)  # Only a polling bound; ordering depends on observed stops.
    raise AssertionError('No fault point reached (requires a compatible dynamically linked CLI)')


def complete(proc):
    stdout, stderr = proc.communicate(timeout=10)
    return decode(proc.returncode, stdout, stderr)


class Sandbox:
    def __init__(self, binary, shim, root, seed_private_db=False):
        self.binary, self.shim = binary, shim
        self.project = root / 'project'
        self.project.mkdir(parents=True)
        (self.project / 'README.md').write_text('Synthetic projection evidence\n')
        self.snapshots = self.project / '.acf/local/snapshots'
        self.first = self.snapshots / 'overview-r000001.md'
        self.second = self.snapshots / 'overview-r000002.md'
        self.env = {**os.environ, 'HOME': str(root), 'ACF_DATA_HOME': str(root / 'data'),
                    'ACF_CACHE_HOME': str(root / 'cache'), 'XDG_CONFIG_HOME': str(root / 'config'),
                    'XDG_DATA_HOME': str(root / 'xdg')}
        for name in tuple(self.env):
            if name == 'LD_PRELOAD' or name.startswith('ACF_TEST_'):
                del self.env[name]
        paths = self.call('paths')
        assert paths['data'] == self.env['ACF_DATA_HOME'] and paths['cache'] == self.env['ACF_CACHE_HOME']
        self.call('init', '--yes')
        scope = self.call('status')['mount']['scope']
        self.state_db = root / 'data' / 'nodes' / scope['node_id'] / 'mounts' / scope['mount_id'] / 'state.sqlite'
        if seed_private_db:
            self.call(*self.approved('memory', 'propose', '--kind', 'fact', '--title', 'Control record',
                                     '--body', 'Pre-existing synthetic data', '--source', 'README.md'))
        self.call(*self.approved('overview', '--prepare-versions'))
        assert self.call(*self.approved(*PUBLISH))['sequence'] == 1
        self.original = self.first.read_bytes()
        self.call(*self.approved('view-auto', 'enable', '--after', 'tasks'))
        self.binding = self.call('overview', '--host-binding')['binding']

    def call(self, *args, expected=0):
        proc = subprocess.run([self.binary, '--json', *args], cwd=self.project, env=self.env,
                              capture_output=True, timeout=10)
        return decode(proc.returncode, proc.stdout, proc.stderr, expected)

    def approved(self, *args):
        return (*args, '--apply', self.call(*args)['preview_token'], '--yes')

    def start_args(self):
        return self.approved('task', 'start', '--event', str(uuid.uuid4()), '--goal', SECRET,
                             '--source', 'README.md', '--expect-host-binding', self.binding)

    @contextmanager
    def child(self, args, fault=None, stop_busy=False, pause_registry_close=False, pause_private_journal=False):
        env = {**self.env, 'LD_PRELOAD': str(self.shim)}
        if fault:
            env.update(ACF_TEST_SNAPSHOT_DIR=str(self.snapshots), ACF_TEST_SNAPSHOT_FAULT=fault)
        if stop_busy:
            env['ACF_TEST_STOP_BUSY'] = '1'
        if pause_registry_close:
            env['ACF_TEST_PAUSE_REGISTRY_CLOSE'] = str(Path(env['ACF_DATA_HOME']) / 'registry.sqlite')
            env['ACF_TEST_PRIVATE_DB'] = str(self.state_db)
        if pause_private_journal:
            env['ACF_TEST_PAUSE_PRIVATE_JOURNAL'] = f'{self.state_db}-journal'
        proc = subprocess.Popen([self.binary, '--json', *args], cwd=self.project, env=env,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.kill()
            proc.communicate(timeout=10)

    def unchanged_pointer(self):
        latest = self.call(*LATEST)
        assert latest['state'] == 'stale' and latest['sequence'] == 1, latest
        assert self.first.read_bytes() == self.original

    def private_saved(self, args):
        items = self.call('task', 'list')['items']
        assert len(items) == 1, items
        record = self.call('task', 'resume', items[0]['record']['task_id'])['record']
        assert record['goal'] == SECRET and record['revision'] == 1
        before = {p.name: p.read_bytes() for p in self.snapshots.iterdir()}
        replay = self.call(*args)
        assert replay['status'] == 'already_saved' and replay['task_id'] == record['task_id']
        assert 'local_view' not in replay
        assert {p.name: p.read_bytes() for p in self.snapshots.iterdir()} == before
        return record['task_id']


def assert_snapshot(file, task_id, tasks=1):
    content = file.read_bytes()
    marker, _, body = content.partition(b'\n')
    digest = hashlib.sha256(body).hexdigest().encode()
    assert marker == b'<!-- acf:overview-view v1 ' + digest + b' -->'
    assert f'| Task states | Available | {tasks} |'.encode() in body
    assert SECRET.encode() not in body and task_id.encode() not in body
    assert file.stat().st_mode & 0o777 == 0o600
    return content


def interrupted_init_view(binary, shim, root, fault):
    project = root / 'project'
    project.mkdir(parents=True)
    home = root / 'home'
    home.mkdir()
    local = project / '.acf/local'
    env = {name: value for name, value in os.environ.items()
           if name != 'LD_PRELOAD' and not name.startswith('ACF_TEST_')}
    env.update(HOME=str(home), ACF_DATA_HOME=str(root / 'data'), ACF_CACHE_HOME=str(root / 'cache'),
               XDG_CONFIG_HOME=str(root / 'config'), XDG_DATA_HOME=str(root / 'xdg'))

    def call(*args, inject=False):
        child_env = {**env, 'LD_PRELOAD': str(shim), 'ACF_TEST_SNAPSHOT_DIR': str(local),
                     'ACF_TEST_SNAPSHOT_FAULT': fault} if inject else env
        proc = subprocess.run([binary, '--json', *args], cwd=project, env=child_env, capture_output=True, timeout=10)
        return decode(proc.returncode, proc.stdout, proc.stderr)

    paths = call('paths')
    assert paths['data'] == env['ACF_DATA_HOME'] and paths['cache'] == env['ACF_CACHE_HOME']
    flags = ('init', '--with-overview', '--prepare-versions')
    preview = call(*flags, '--preview')
    assert not (project / '.acf').exists() and not (root / 'data').exists()
    result = call(*flags, '--apply', preview['preview_token'], '--yes', inject=True)
    assert result['applied'] and result['version_tracking']['state'] == 'ready'
    assert call('status')['mount']['active'] and call(*STATUS)['state'] == 'off'
    assert not (root / 'data/nodes').exists()
    report = result['local_overview']
    if fault == 'temp-enospc':
        assert report['state'] == 'failed', report
        assert call('snapshot', 'review', 'overview')['state'] == 'missing'
        assert not list(local.glob('.acf-tmp-*'))
        # Retry only the view; do not reinitialize or change the mount.
        target = ('overview', '--write-view')
        assert call(*target, '--apply', call(*target)['preview_token'], '--yes')['applied']
    else:
        assert report['state'] == 'unknown' and report['code'] == 'view_durability_unknown', report
        assert (local / 'overview.md').read_bytes() == preview['details']['local_overview']['after'].encode()
    assert call('snapshot', 'review', 'overview')['state'] == 'intact'
    print(f'init view {fault}: initialization remains applied, view reported independently as {report["state"]}')


def interrupted_private_commit(s):
    # The control record makes the fault hit the first task INSERT, not schema creation.
    control = s.call('memory', 'list')
    assert len(control['items']) == 1 and s.call('task', 'resolve')['state'] == 'empty'
    args = s.start_args()
    with s.child(args, pause_private_journal=True) as writer:
        wait_stopped(writer)
        assert s.state_db.with_suffix('.sqlite-journal').is_file()
        writer.kill()
        stdout, _ = writer.communicate(timeout=10)
        assert writer.returncode == -signal.SIGKILL and not stdout
    assert s.call('task', 'list')['items'] == [] and s.call('task', 'resolve')['state'] == 'empty'
    assert s.call('memory', 'list') == control
    # A fresh preview does not resurrect the abandoned operation.
    assert s.call(*args[:-3])['applied'] is False and s.call('task', 'list')['items'] == []
    latest = s.call(*LATEST)
    assert latest['state'] == 'matches_counts' and latest['sequence'] == 1
    assert set(s.snapshots.iterdir()) == {s.first} and s.first.read_bytes() == s.original
    print('SIGKILL before private commit: no task to resume, control record and confirmed snapshot intact')


def interrupted(s, after_rename):
    args = s.start_args()
    with s.child(args, 'pause-after-rename' if after_rename else 'pause-before-rename') as writer:
        wait_stopped(writer)
        assert s.second.exists() == after_rename
        writer.kill()
        stdout, _ = writer.communicate(timeout=10)
        assert writer.returncode == -signal.SIGKILL and not stdout
    s.unchanged_pointer()
    task_id = s.private_saved(args)
    if after_rename:
        original = assert_snapshot(s.second, task_id)
        assert s.call(*PUBLISH, expected=3)['code'] == 'view_conflict'
        assert s.second.read_bytes() == original
        s.unchanged_pointer()
    else:
        temps = list(s.snapshots.glob('.acf-tmp-*'))
        assert len(temps) == 1 and not s.second.exists()
        temp_body = assert_snapshot(temps[0], task_id)
        assert s.call(*s.approved(*PUBLISH))['sequence'] == 2
        assert s.call(*LATEST)['state'] == 'matches_counts'
        assert_snapshot(s.second, task_id)
        assert temps[0].read_bytes() == temp_body  # No implied cleanup or adoption.
    print(f'SIGKILL {"after" if after_rename else "before"} rename: private commit recovered, pointer independent')


def sync_failure(s, fault):
    args = s.start_args()
    with s.child(args, fault) as writer:
        saved = complete(writer)
    after_rename = fault == 'dir-eio'
    assert saved['status'] == 'saved' and saved['revision'] == 1
    result = saved['local_view']
    assert result['state'] == ('unknown' if after_rename else 'failed'), result
    if after_rename:
        assert result['code'] == 'view_durability_unknown'
        assert_snapshot(s.second, saved['task_id'])
    else:
        assert not s.second.exists() and not list(s.snapshots.glob('.acf-tmp-*'))
    s.unchanged_pointer()
    assert s.private_saved(args) == saved['task_id']
    print(f'{fault}: private success with independent {result["state"]} publication receipt')


def stop_in_flight(s):
    stop_args = s.approved(*STOP)
    with s.child(s.start_args(), 'pause-after-rename') as writer:
        wait_stopped(writer)
        assert s.second.exists()
        with s.child(stop_args, stop_busy=True) as stopper:
            wait_stopped(stopper)  # The actual stop apply hit the writer's SQLite lock.
            writer.send_signal(signal.SIGCONT)
            saved = complete(writer)
            assert saved['status'] == 'saved' and saved['local_view']['sequence'] == 2
            stopper.send_signal(signal.SIGCONT)
            stopped = complete(stopper)
            assert stopped['applied'] and stopped['state'] == 'off'
    assert s.call(*STATUS)['state'] == 'off'
    latest = s.call(*LATEST)
    assert latest['state'] == 'matches_counts' and latest['sequence'] == 2
    second = assert_snapshot(s.second, saved['task_id'])
    assert s.first.read_bytes() == s.original
    later = s.call(*s.start_args())
    assert later['status'] == 'saved' and 'local_view' not in later
    latest = s.call(*LATEST)
    assert latest['state'] == 'stale' and latest['sequence'] == 2
    assert s.second.read_bytes() == second and set(s.snapshots.iterdir()) == {s.first, s.second}
    print('in-flight stop: lock contention observed, publication finishes first, later commits do not publish')


def stop_before_projection(s):
    args = s.start_args()
    stop_args = s.approved(*STOP)
    with s.child(args, pause_registry_close=True) as writer:
        wait_stopped(writer)
        # A second CLI can already see the private write and acquire the registry lock.
        s.private_saved(args)
        s.unchanged_pointer()
        assert set(s.snapshots.iterdir()) == {s.first}
        assert s.call(*stop_args)['state'] == 'off'
        writer.send_signal(signal.SIGCONT)
        saved = complete(writer)
        assert saved['status'] == 'saved' and saved['local_view'] == {'state': 'stopped'}, saved
    s.unchanged_pointer()
    assert s.call(*STATUS)['state'] == 'off' and set(s.snapshots.iterdir()) == {s.first}
    print('stop before projection: private commit remains, stopped lease cannot publish')


def reordered_publishers(s):
    with s.child(s.start_args(), pause_registry_close=True) as older:
        wait_stopped(older)
        (first,) = s.call('task', 'list')['items']
        assert first['record']['revision'] == 1
        s.unchanged_pointer()
        newer = s.call(*s.start_args())
        assert newer['status'] == 'saved' and newer['local_view']['sequence'] == 2
        second = assert_snapshot(s.second, newer['task_id'], tasks=2)
        older.send_signal(signal.SIGCONT)
        saved = complete(older)
        assert saved['status'] == 'saved' and saved['local_view']['sequence'] == 3
        assert saved['task_id'] == first['record']['task_id'] != newer['task_id']
    latest = s.call(*LATEST)
    assert latest['state'] == 'matches_counts' and latest['sequence'] == 3
    assert_snapshot(s.project / latest['path'], saved['task_id'], tasks=2)
    assert s.second.read_bytes() == second and s.first.read_bytes() == s.original
    print('reordered publishers: older commit publishes last without rolling back counts or prior files')


if __name__ == '__main__':
    binary = Path(sys.argv[1]).resolve(strict=True)
    source = Path(__file__).resolve().parents[1] / 'tests/fixtures/projection_fault.c'
    with tempfile.TemporaryDirectory(prefix='acf-projection-') as tmp:
        root = Path(tmp).resolve()
        shim = root / 'fault.so'
        subprocess.run(['cc', '-Wall', '-Wextra', '-Werror', '-shared', '-fPIC', source,
                        '-ldl', '-o', shim], check=True)
        for fault in ('temp-enospc', 'dir-eio'):
            interrupted_init_view(binary, shim, root / f'init-{fault}', fault)
        interrupted_private_commit(Sandbox(binary, shim, root / 'private-commit', seed_private_db=True))
        for name, check in (
            ('before-rename', lambda s: interrupted(s, False)),
            ('after-rename', lambda s: interrupted(s, True)),
            ('temp-enospc', lambda s: sync_failure(s, 'temp-enospc')),
            ('dir-eio', lambda s: sync_failure(s, 'dir-eio')),
            ('stop-in-flight', stop_in_flight),
            ('stop-before-projection', stop_before_projection),
            ('reordered-publishers', reordered_publishers),
        ):
            check(Sandbox(binary, shim, root / name))
