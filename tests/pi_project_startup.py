#!/usr/bin/env python3
"""Linux: discover the repository adapter in real Pi TUI, using an offline provider."""
import errno
import fcntl
import json
import os
from pathlib import Path
import pty
import select
import shutil
import struct
import subprocess
import sys
import termios
from tempfile import TemporaryDirectory
import time

ROOT = Path(__file__).resolve().parent.parent
ACF = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / 'target/debug/acf').resolve(strict=True)
OFFER = 'Enable private ACF handoff review?'
REVIEW = 'Save one unverified private memory candidate?'


def tui(args, project, env, steps):
    master, slave = pty.openpty()
    try:
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack('HHHH', 40, 160, 0, 0))
        proc = subprocess.Popen(args, cwd=project, env=env, stdin=slave, stdout=slave, stderr=slave)
    finally:
        os.close(slave)
    output = b''
    try:
        for marker, reply in steps:
            marker = marker.encode('utf-8')
            deadline = time.monotonic() + 12
            while marker not in output:
                remaining = deadline - time.monotonic()
                assert remaining > 0 and select.select([master], [], [], remaining)[0], (marker, output[-1500:])
                chunk = os.read(master, 65536)
                assert chunk, (marker, output[-1500:])
                output += chunk
            output = output.split(marker, 1)[1]
            if reply:
                os.write(master, reply)
        deadline = time.monotonic() + 5
        while True:
            remaining = deadline - time.monotonic()
            assert remaining > 0, output[-1500:]
            if not select.select([master], [], [], min(remaining, 0.2))[0]:
                # Ctrl-D during turn settlement is ignored; retry once the editor is idle.
                os.write(master, b'\x04')
                continue
            try:
                if not os.read(master, 65536):
                    break
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise
                break
        assert proc.wait(timeout=3) == 0
    finally:
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        os.close(master)


def check(tmp):
    project = tmp / 'workspace'
    for path in ('.pi/extensions/acf-receipts.ts', 'integrations/pi/acf-receipts.ts'):
        target = project / path
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / path, target)
    (project / 'docs').mkdir()
    (project / 'docs/procedure.md').write_text('Check 0123456789ab before retrying.\n')
    agent = tmp / 'agent'
    env = {**os.environ, 'HOME': str(tmp), 'TERM': 'xterm-256color', 'ACF_DATA_HOME': str(tmp / 'data'),
           'ACF_CACHE_HOME': str(tmp / 'cache'), 'ACF_PI_BINARY': str(ACF)}
    args = ['pi', '--agent-dir', str(agent), '--offline', '--no-session', '-nc', '--no-builtin-tools',
            '--provider', 'acf-test', '--model', 'fixture', '-e', str(ROOT / 'tests/fixtures/pi-receipts-provider.ts')]

    def acf(*args):
        result = json.loads(subprocess.check_output([ACF, '--json', *args], cwd=project, env=env, timeout=10))
        assert result['ok'], result['error']
        return result['data']

    acf('init', '--yes')
    project_state = {p.relative_to(project): p.read_bytes() for p in project.rglob('*') if p.is_file()}
    approved = [*args, '--approve']
    # Escape declines authorization. After the UI settles, quit without entering a command.
    tui(approved, project, env, [(OFFER, b'\x1b'), ('ACF: handoff not enabled', None)])
    assert not acf('memory', 'list')['items']

    prompt = '核对重试流程，提议可复用的处理方法\r'.encode()
    enabled = 'progress on; candidates on'
    tui(approved, project, env, [(OFFER, b'\r'), (enabled, prompt), (REVIEW, b'\x1b'),
                                ('ACF: candidate declined; nothing saved', None)])
    assert not acf('memory', 'list')['items']

    tui(approved, project, env, [(OFFER, b'\r'), (enabled, prompt), (REVIEW, b'\r'),
                                ('private memory candidate saved:', None)])
    assert len(acf('memory', 'list')['items']) == 1
    assert project_state == {p.relative_to(project): p.read_bytes() for p in project.rglob('*') if p.is_file()}

    # Non-TUI has no startup dialogue; discovery still respects Pi trust.
    for trust, expected in [('--approve', True), ('--no-approve', False)]:
        request = json.dumps({'type': 'get_commands', 'id': 'startup-test'}) + '\n'
        with subprocess.Popen([*args, trust, '--mode', 'rpc'], cwd=project, env=env, stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as proc:
            proc.stdin.write(request)
            proc.stdin.flush()
            try:
                assert select.select([proc.stdout], [], [], 12)[0], 'RPC startup did not respond'
                reply = json.loads(proc.stdout.readline())
                assert reply['id'] == 'startup-test' and reply['success'], reply
                commands = [c for c in reply['data']['commands'] if c['name'] == 'acf-capture']
                assert len(commands) == int(expected), reply
                if commands:
                    assert commands[0]['sourceInfo']['scope'] == 'project', commands
            finally:
                proc.stdin.close()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


if __name__ == '__main__':
    with TemporaryDirectory(prefix='acf-pi-project-startup-') as folder:
        check(Path(folder))
    print('Pi project startup: trusted discovery, independent memory review, no project record writes: OK')
