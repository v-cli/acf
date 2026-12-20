#!/usr/bin/env python3
"""Exercise the actual Pi RPC host with a synthetic, offline provider and ACF roots."""
from pathlib import Path
from queue import Queue
from tempfile import TemporaryDirectory
from threading import Thread
import json
import os
import subprocess
import sys
import uuid

ROOT = Path(__file__).resolve().parent.parent
ACF = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / 'target/debug/acf').resolve()
TASK = '01234567-89ab-4def-8123-0123456789ab'


def files(root):
    return {p.relative_to(root): p.read_bytes() if p.is_file() else None for p in root.rglob('*')}


def verify(tmp):
    project = tmp / 'workspace'
    project.mkdir()
    (project / 'README.md').write_text('Synthetic source for grant-change test\n')
    data, cache, agent = (tmp / name for name in ('data', 'cache', 'agent'))
    # Simulate lost responses and a read-only query outage without touching actual run writes.
    shim = tmp / 'acf-rpc-fixture'
    shim.write_text(f'''#!{sys.executable}
import subprocess, sys
from pathlib import Path
base = Path(__file__).parent
args = sys.argv[1:]
if 'overview' in args and '--expect-host-binding' in args and (base / 'no-overview').exists():
    sys.exit(1)
if 'capture-failures' in args and '--apply' in args and (base / 'lose-receipt').exists():
    (base / 'lose-receipt').unlink()
    sys.exit(subprocess.run([{str(ACF)!r}, *args], stdout=subprocess.DEVNULL, check=False).returncode)
sys.exit(subprocess.run([{str(ACF)!r}, *args], check=False).returncode)
''')
    shim.chmod(0o700)
    env = {**os.environ, 'ACF_DATA_HOME': str(data), 'ACF_CACHE_HOME': str(cache), 'ACF_PI_BINARY': str(shim)}

    def acf(*args):
        return json.loads(subprocess.check_output([ACF, '--json', *args], cwd=project, env=env))

    assert acf('init', '--no-instructions', '--yes')['ok']
    before = (files(project), files(data), files(cache))
    args = ['pi', '--agent-dir', str(agent), '--mode', 'rpc', '--offline', '--no-session', '-ne', '-nc',
            '--no-builtin-tools', '--provider', 'acf-test', '--model', 'fixture',
            '-e', ROOT / 'tests/fixtures/pi-receipts-provider.ts', '-e', ROOT / 'integrations/pi/acf-receipts.ts']
    log = tmp / 'stderr'
    with log.open('w+') as stderr:
        proc = subprocess.Popen(args, cwd=project, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                stderr=stderr, text=True)
        lines = Queue()
        seen = []

        def reader():
            try:
                for line in proc.stdout:
                    lines.put(json.loads(line))
            except Exception as exc:
                lines.put(exc)
            finally:
                lines.put(None)

        Thread(target=reader, daemon=True).start()

        def send(kind, **body):
            ident = body.pop('id', str(uuid.uuid4()))
            proc.stdin.write(json.dumps(dict(type=kind, id=ident, **body)) + '\n')
            proc.stdin.flush()
            return ident

        def await_event(match, start=0):
            for event in seen[start:]:
                if match(event):
                    return event
            while True:
                event = lines.get(timeout=12)
                if event is None or isinstance(event, Exception):
                    raise RuntimeError(f'RPC stream closed or invalid: {event}')
                seen.append(event)
                if match(event):
                    return event

        def response(ident, start):
            event = await_event(lambda e: e.get('type') == 'response' and e.get('id') == ident, start)
            assert event['success'], event

        def status(text, start):
            return await_event(lambda e: e.get('statusKey') == 'acf-receipts' and text in e.get('statusText', ''), start)

        def enable(yes, task=TASK):
            start = len(seen)
            request = send('prompt', message=f'/acf-capture on {task}')
            confirm = await_event(lambda e: e.get('method') == 'confirm' and 'temporary ACF' in e['title'], start)
            send('extension_ui_response', **{'id': confirm['id'], 'confirmed': yes})
            status('capture enabled' if yes else 'capture declined', start)
            response(request, start)

        def prompt(message):
            start = len(seen)
            response(send('prompt', message=message), start)
            await_event(lambda e: e.get('type') == 'agent_settled', start)
            return start

        def notification(text, start):
            return await_event(lambda e: e.get('method') == 'notify' and text in e.get('message', ''), start)

        def review(turn, revision=1):
            start = len(seen)
            request = send('prompt', message=f'/acf-capture save {turn} {revision}')
            confirm = await_event(lambda e: e.get('method') == 'confirm' and e.get('title') == 'Save one private ACF run?', start)
            assert 'failed tool calls = 1.' in confirm['message'], confirm
            assert 'PRIVATE_TEST_TOOL_FAILURE' not in confirm['message'], confirm
            return start, request, confirm

        def eligible_turn():
            start = prompt('FAIL_FIXTURE')
            offer = notification('review with /acf-capture save ', start)
            return int(offer['message'].split('review with /acf-capture save ')[1].split()[0])

        def approve_auto(yes, revision=1):
            start = len(seen)
            request = send('prompt', message=f'/acf-capture auto on {revision}')
            confirm = await_event(lambda e: e.get('method') == 'confirm' and 'Automatically save private ACF' in e.get('title', ''), start)
            assert '10 minutes' in confirm['message'] and 'at most 8' in confirm['message']
            assert 'No task updates, memory candidates' in confirm['message']
            send('extension_ui_response', id=confirm['id'], confirmed=yes)
            notification('automatic run saving enabled' if yes else 'automatic run saving declined', start)
            response(request, start)

        def count_runs():
            return len(acf('run', 'list')['data']['items'])

        try:
            start = len(seen)
            request = send('prompt', message='/acf-capture status')
            await_event(lambda e: e.get('method') == 'notify' and e.get('message') == 'ACF: capture not enabled', start)
            response(request, start)
            enable(False)
            start = prompt('Synthetic no-consent turn')
            assert not any(e.get('statusKey') == 'acf-receipts' for e in seen[start:])
            enable(True)
            start = prompt('Synthetic successful turn')
            receipt = status('turn 1 completed; calls 2, errors 1, not run 1', start)['statusText']
            assert 'live tasks' not in receipt and 'nothing saved' in receipt, receipt
            await_event(lambda e: e.get('method') == 'notify' and 'live tasks empty, memories empty, runs empty' in e.get('message', ''), start)
            status('turn 2 completed; calls 0', start)
            assert all('PRIVATE_TEST_TOOL_BODY' not in json.dumps(e) for e in seen if e.get('type') == 'extension_ui_request')

            start = len(seen)
            response(send('prompt', message='ABORT_FIXTURE'), start)
            await_event(lambda e: e.get('type') == 'tool_execution_start' and e.get('toolName') == 'acf_test_wait', start)
            response(send('abort'), start)
            status('interrupted', start)
            await_event(lambda e: e.get('type') == 'agent_settled', start)
            assert (files(project), files(data), files(cache)) == before

            start = len(seen)
            response(send('new_session'), start)
            start = prompt('Synthetic after session switch')
            assert not any(e.get('statusText', '').startswith('ACF: turn') for e in seen[start:])
            enable(True)
            plan = acf('node', 'attach', '--source', 'docs/')
            assert plan['ok'], plan
            assert acf('node', 'attach', '--source', 'docs/', '--apply', plan['data']['preview_token'], '--yes')['ok']
            changed = (files(project), files(data), files(cache))
            start = prompt('Synthetic after mount grants change')
            status('mount changed or unavailable; capture disabled', start)
            assert not any('live tasks' in json.dumps(e) for e in seen[start:] if e.get('type') == 'extension_ui_request')
            assert (files(project), files(data), files(cache)) == changed

            task = acf('task', 'checkpoint', '--goal', 'Synthetic save target', '--yes')['data']['task_id']
            enable(True, task)
            turn = eligible_turn()
            state_before_review = (files(project), files(data), files(cache))
            assert not acf('run', 'list')['data']['items'], 'observation alone saved a run'
            start, request, confirm = review(turn)
            assert task in confirm['message']
            send('extension_ui_response', id=confirm['id'], confirmed=False)
            notification('save not attempted; confirmation declined', start)
            response(request, start)
            assert (files(project), files(data), files(cache)) == state_before_review

            start, request, confirm = review(turn)
            (tmp / 'no-overview').touch()
            send('extension_ui_response', id=confirm['id'], confirmed=True)
            notification('private run saved:', start)
            notification('post-save live overview unavailable', start)
            response(request, start)
            (tmp / 'no-overview').unlink()
            assert len(acf('run', 'list')['data']['items']) == 1
            assert files(project) == state_before_review[0]

            turn = eligible_turn()
            start, request, confirm = review(turn)
            (tmp / 'lose-receipt').touch()
            send('extension_ui_response', id=confirm['id'], confirmed=True)
            notice = notification('save result unknown for run', start)['message']
            response(request, start)
            assert len(acf('run', 'list')['data']['items']) == 2
            start, request, confirm = review(turn)
            send('extension_ui_response', id=confirm['id'], confirmed=True)
            restored = notification('private run already saved:', start)['message']
            run_id = restored.split('already saved: ')[1].split()[0]
            assert f'run {run_id};' in notice, (restored, notice)
            response(request, start)
            assert len(acf('run', 'list')['data']['items']) == 2

            # Binding changes after review but before commit: reject rather than redirect.
            turn = eligible_turn()
            start, request, confirm = review(turn)
            plan = acf('node', 'attach', '--source', 'README.md')
            assert acf('node', 'attach', '--source', 'README.md', '--apply', plan['data']['preview_token'], '--yes')['ok']
            send('extension_ui_response', id=confirm['id'], confirmed=True)
            status('mount changed or unavailable; capture disabled', start)
            response(request, start)
            assert len(acf('run', 'list')['data']['items']) == 2

            enable(True, task)
            old_turn = eligible_turn()
            approve_auto(False)
            assert eligible_turn() > old_turn and count_runs() == 2
            baseline = (files(project), files(data), files(cache))
            approve_auto(True)
            assert (files(project), files(data), files(cache)) == baseline, 'enabling wrote or backfilled'
            start = prompt('Synthetic success and a nonexecuted tool under auto approval')
            assert count_runs() == 2
            assert not any(e.get('method') == 'confirm' for e in seen[start:])

            start = prompt('FAIL_FIXTURE')
            notification('under session approval', start)
            assert count_runs() == 3
            assert not any(e.get('method') == 'confirm' for e in seen[start:])
            start = len(seen)
            response(send('prompt', message='/acf-capture auto off'), start)
            notification('automatic run saving disabled', start)
            eligible_turn()
            assert count_runs() == 3

            approve_auto(True)
            acf('task', 'checkpoint', '--task', task, '--expected', '1', '--goal', 'Revised synthetic target', '--yes')
            start = prompt('FAIL_FIXTURE')
            notification('task revision changed', start)
            notification('automatic run saving disabled after preview rejection', start)
            assert count_runs() == 3
            approve_auto(True, revision=2)
            (tmp / 'lose-receipt').touch()
            start = prompt('FAIL_FIXTURE')
            notice = notification('save result unknown for run', start)['message']
            notification('automatic run saving disabled after unknown result', start)
            turn = int(notice.split('retry /acf-capture save ')[1].split()[0])
            assert count_runs() == 4
            start = prompt('FAIL_FIXTURE')
            assert count_runs() == 4 and not any('under session approval' in e.get('message', '') for e in seen[start:])
            start, request, confirm = review(turn, revision=2)
            send('extension_ui_response', id=confirm['id'], confirmed=True)
            notification('private run already saved:', start)
            response(request, start)
            assert count_runs() == 4

            approve_auto(True, revision=2)
            for n in range(8):
                start = prompt('FAIL_FIXTURE')
                notification('under session approval', start)
                assert count_runs() == 5 + n
            notification('automatic run saving limit reached; disabled', start)
            eligible_turn()
            assert count_runs() == 12
            assert not acf('memory', 'list')['data']['items']

            approve_auto(True, revision=2)
            plan = acf('node', 'attach', '--source', 'docs/')
            assert acf('node', 'attach', '--source', 'docs/', '--apply', plan['data']['preview_token'], '--yes')['ok']
            start = prompt('FAIL_FIXTURE')
            status('mount changed or unavailable; capture disabled', start)
            assert count_runs() == 12
            enable(True, task)
            approve_auto(True, revision=2)
            start = len(seen)
            response(send('new_session'), start)
            enable(True, task)
            turn = eligible_turn()
            assert count_runs() == 12
            review(turn, revision=2)
            before_disconnect = (files(project), files(data), files(cache))
            proc.stdin.close()
            proc.wait(timeout=12)
            assert (files(project), files(data), files(cache)) == before_disconnect
            assert all('PRIVATE_TEST_TOOL_FAILURE' not in json.dumps(e) for e in seen if e.get('type') == 'extension_ui_request')
        except Exception:
            stderr.seek(0)
            print(stderr.read(), file=sys.stderr)
            print(seen[-12:], file=sys.stderr)
            raise
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


if __name__ == '__main__':
    with TemporaryDirectory(prefix='acf-pi-rpc-') as folder:
        verify(Path(folder))
    print('Pi RPC: read-only receipts, individual and bounded session approvals, replay, overview outage, mount changes, and disconnect verified.')
