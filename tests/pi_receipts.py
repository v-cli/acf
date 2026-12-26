#!/usr/bin/env python3
"""Exercise the actual Pi RPC host with a synthetic, offline provider and ACF roots."""
from pathlib import Path
from queue import Queue
from tempfile import TemporaryDirectory
from threading import Thread
import hashlib
import json
import os
import runpy
import subprocess
import sys
import uuid

ROOT = Path(__file__).resolve().parent.parent
ACF = Path(sys.argv[1] if len(sys.argv) > 1 else ROOT / 'target/debug/acf').resolve()
PREVIOUS = Path(sys.argv[2]).resolve(strict=True) if len(sys.argv) > 2 else None
TASK = '01234567-89ab-4def-8123-0123456789ab'


def files(root):
    return {p.relative_to(root): p.read_bytes() if p.is_file() else None for p in root.rglob('*')}


def verify(tmp, installed=False, journey=None, progress=False, lost_apply='start', upgrade_journey=False, expected_journey=None):
    origin = tmp / 'workspace'
    project = tmp / 'copy' if journey in ('mount-copy', 'mount-copy-resume') else origin
    mount_journey = journey in ('mount-copy', 'mount-copy-resume', 'mount-origin-resume')
    existing = mount_journey or journey in ('resume', 'rollback', 'reactivate', 'unknown-resume', 'candidate-resume')
    unknown_task = journey in ('unknown-start', 'unknown-resume')
    cli = PREVIOUS if journey == 'rollback' else ACF
    if journey == 'mount-copy' or not existing:
        project.mkdir()
    if not existing:
        source = f'Build check: {uuid.uuid4().hex[:12]}\n' if journey else 'Synthetic source for grant-change test\n'
        (project / 'README.md').write_text(source)
        if journey == 'projection':
            (project / 'AGENTS.md').write_text('# Keep this user-authored instruction\n')
        if progress or journey == 'projection':
            (project / 'docs').mkdir()
            (project / 'docs/check.md').write_text(f'Passed: {uuid.uuid4().hex[:12]}\n')
        if journey == 'candidate-start':
            (project / 'docs').mkdir(exist_ok=True)
            (project / 'docs/input.txt').touch()
        if progress or journey in ('candidates', 'projection', 'candidate-start'):
            (project / 'docs').mkdir(exist_ok=True)
            (project / 'docs/procedure.md').write_text(f'Check {uuid.uuid4().hex[:12]} before retrying.\n')
    data, cache, agent = (tmp / name for name in ('data', 'cache', 'agent'))
    # Simulate lost responses and a read-only query outage without altering CLI storage.
    shim = tmp / 'acf-rpc-fixture'
    shim.write_text(f'''#!{sys.executable}
import json, subprocess, sys
from pathlib import Path
base = Path(__file__).parent
args = sys.argv[1:]
if {unknown_task!r} and args[2:4] == ['--json', 'task'] and '--apply' in args:
    command = args[4]
    with (base / 'task-applies').open('a') as log:
        log.write(command + '\\n')
    if command == {lost_apply!r} and (base / 'lose-task-receipt').exists():
        (base / 'lose-task-receipt').unlink()
        result = subprocess.run([{str(ACF)!r}, *args], stdout=subprocess.PIPE, check=True)
        receipt = json.loads(result.stdout)
        assert receipt['ok'] and receipt['data']['status'] == ('saved' if command == 'start' else 'updated'), receipt
        sys.exit(0)  # The intact private commit is not visible in the host's reply.
if 'overview' in args and '--expect-host-binding' in args and (base / 'no-overview').exists():
    sys.exit(1)
if 'capture-failures' in args and '--apply' in args and (base / 'lose-receipt').exists():
    (base / 'lose-receipt').unlink()
    sys.exit(subprocess.run([{str(ACF)!r}, *args], stdout=subprocess.DEVNULL, check=False).returncode)
sys.exit(subprocess.run([{str(ACF)!r}, *args], check=False).returncode)
''')
    shim.chmod(0o700)
    env = {**os.environ, 'ACF_DATA_HOME': str(data), 'ACF_CACHE_HOME': str(cache), 'ACF_PI_BINARY': str(shim)}

    def acf(*args, cwd=project, expected=0):
        result = subprocess.run([cli, '--json', *args], cwd=cwd, env=env, capture_output=True, timeout=10)
        reply = json.loads(result.stdout)
        assert result.returncode == expected and reply['ok'] == (expected == 0), (reply, result.stderr)
        return reply

    paths = acf('paths')['data']
    assert Path(paths['data']) == data and Path(paths['cache']) == cache
    args = ['pi', '--agent-dir', str(agent), '--mode', 'rpc', '--offline', '--no-session', '-nc',
            '--no-builtin-tools', '--provider', 'acf-test', '--model', 'fixture',
            '-e', ROOT / 'tests/fixtures/pi-receipts-provider.ts']
    if installed:
        # Simulate the documented, user-approved registration in a disposable profile.
        # Normally only the offline model is injected. The receipt-loss case adds a CLI proxy,
        # but still uses the installed binary and auto-discovers its embedded adapter.
        if not unknown_task:
            env['ACF_PI_BINARY'] = str(cli)
        if not existing:
            if upgrade_journey:
                assert journey == 'candidate-start' and PREVIOUS
                for cmd in ('paths', 'init'):
                    flags = ['--yes'] if cmd == 'init' else []
                    result = json.loads(subprocess.check_output([PREVIOUS, '--json', cmd, *flags], cwd=project, env=env))
                    assert result['ok'], result
                    if cmd == 'paths':
                        assert Path(result['data']['data']) == data and Path(result['data']['cache']) == cache
                assert sorted(p.name for p in (project / '.acf').iterdir()) == ['node.toml']
                assert acf('instructions', 'status')['data']['policy'] == 'read-only'
            else:
                assert acf('init', '--yes')['ok']
            assert acf('on')['data']['details']['change'] == 'unchanged'
            if journey == 'candidate-start':
                interact = runpy.run_path(str(ROOT / 'scripts/activation_pty.py'))['interact']
                on = interact(cli, project, env, [('Preview a local overview? [y/N] ', 'n')])
                assert 'Mount: active' in on and 'Host events: unknown' in on
                assert not (project / '.acf/local').exists()
            if journey != 'missing-adapter':
                resource = acf('resource', 'pi-receipts')['data']
                content = resource['content'].encode()
                assert hashlib.sha256(content).hexdigest() == resource['sha256']
                extensions = agent / 'extensions'
                extensions.mkdir(parents=True)
                with (extensions / 'acf-receipts.ts').open('xb') as target:
                    target.write(content)
    else:
        assert acf('init', '--no-instructions', '--yes')['ok']
        args.extend(['-ne', '-e', ROOT / 'integrations/pi/acf-receipts.ts'])
    if journey == 'mount-copy':
        # Only the public declaration and identical evidence bytes go into the copy.
        for key in ('.acf/node.toml', 'README.md', 'docs/check.md'):
            target = project / key
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes((origin / key).read_bytes())
        attach = ('node', 'attach', '--source', 'README.md', '--source', 'docs/', '--source', '.docs/')
        preview = acf(*attach)['data']
        assert acf(*attach, '--apply', preview['preview_token'], '--yes')['data']['applied']
    before = (files(project), files(data), files(cache))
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

        def reviewed(message, title, accept, during_review=None, decline_report=False, approve_report=False):
            start = len(seen)
            request = send('prompt', message=message)
            event = await_event(lambda e: e.get('method') == 'confirm' or e.get('type') == 'agent_settled', start)
            assert event.get('title') == title, event
            if during_review:
                during_review()
            send('extension_ui_response', id=event['id'], confirmed=accept)
            if decline_report or approve_report:
                saved = notification('private task saved:', start)
                second = await_event(lambda e: e.get('method') == 'confirm' or e.get('type') == 'agent_settled', seen.index(saved) + 1)
                assert second.get('title') == 'Save one private success report?', second
                assert '构建说明检查通过' in second['message']
                send('extension_ui_response', id=second['id'], confirmed=approve_report)
            response(request, start)
            if not message.startswith('/'):
                await_event(lambda e: e.get('type') == 'agent_settled', start)
            return start, event['message']

        def candidates():
            evidence = project / 'docs/procedure.md'
            original = evidence.read_text()
            marker = original.split()[1]
            title = 'Save one unverified private memory candidate?'
            message = '核对重试流程，提议可复用的处理方法'
            prior = files(data)
            project_before = files(project)
            prior_task = acf('task', 'resolve')['data']
            prior_runs = acf('run', 'list')['data']
            start, review = reviewed(message, title, False)
            assert marker in review and '重试前的检查' in review and 'docs/procedure.md' in review
            notification('candidate declined', start)
            assert files(data) == prior
            start, _ = reviewed(message, title, True, lambda: evidence.write_text('Edited during review\n'))
            notification('candidate rejected', start)
            assert files(data) == prior
            evidence.write_text(original)
            start, _ = reviewed(message, title, True)
            saved = notification('private memory candidate saved:', start)
            memories = acf('memory', 'list')['data']['items']
            assert len(memories) == 1
            record = memories[0]['record']
            assert record['id'] in saved['message'] and record['revision'] == 1
            assert record['kind'] == 'procedure' and record['status'] == 'candidate'
            assert 'verification' not in record and record['visibility'] == 'private'
            assert marker in record['body'] and record['sources'][0]['path'] == 'docs/procedure.md'
            once = files(data)
            start = prompt(message)
            notification('private memory already present; unchanged', start)
            assert not any(e.get('method') == 'confirm' for e in seen[start:])
            assert not any(record['id'] in json.dumps(e) for e in seen[start:] if e.get('type') == 'message_end')
            assert files(data) == once and files(project) == project_before
            assert acf('task', 'resolve')['data'] == prior_task and acf('run', 'list')['data'] == prior_runs

        def projection():
            def apply(*args):
                preview = acf(*args)
                assert preview['ok'], preview['error']
                result = acf(*args, '--apply', preview['data']['preview_token'], '--yes')
                assert result['ok'], result['error']
                return result['data']

            assert not (project / '.acf/local').exists()
            apply('overview', '--prepare-versions')
            apply('view-auto', 'enable', '--after', 'tasks')
            reviewed('/acf-capture tasks on --progress --candidates', 'Enable private ACF handoff review?', True)
            start, _ = reviewed('核对构建说明，检查通过后下次补空输入用例', 'Create one private ACF task?', False)
            notification('nothing saved', start)
            assert not (project / '.acf/local').exists()
            start, _ = reviewed('核对构建说明，检查通过后下次补空输入用例', 'Create one private ACF task?', True, decline_report=True)
            notification('private task saved:', start)
            notice = notification('local view published:', start)
            latest = acf('overview', '--latest-version')['data']
            assert latest['sequence'] == 1 and latest['path'] in notice['message']
            report = (project / latest['path']).read_text()
            assert '| Task states | Available | 1 |' in report and '核对构建说明' not in report
            next_path = (project / latest['path']).with_name('overview-r000002.md')
            next_path.write_text('User file')
            next_path.chmod(0o600)
            start, _ = reviewed('更改下一步', 'Update private ACF next steps?', True)
            notification('local view: publication failed; private save is separate', start)
            notification('private task updated:', start)
            assert next_path.read_text() == 'User file' and (project / latest['path']).read_text() == report
            start = prompt('更改下一步')
            notification('no change; nothing saved', start)
            assert not any('publication' in e.get('message', '') for e in seen[start:] if e.get('type') == 'extension_ui_request')
            assert acf('task', 'resolve')['data']['record']['revision'] == 2
            assert acf('overview', '--latest-version')['data']['sequence'] == 1
            start, _ = reviewed('检查边界结果', 'Save one private success report?', True)
            notification('private progress saved:', start)
            candidates()
            assert acf('overview', '--latest-version')['data']['sequence'] == 1
            # Rejecting the second scope keeps the view authorization but does not restart Pi capture.
            start, _ = reviewed('/acf-capture off --with-view', 'Stop automatic ACF local views?', False)
            notification('local view stop declined, authorization unchanged', start)
            status('capture disabled', start)
            assert acf('view-auto', 'status')['data']['state'] == 'active'
            start, _ = reviewed('/acf-capture off --with-view', 'Stop automatic ACF local views?', True)
            notification('Pi capture and automatic local views stopped', start)
            assert acf('view-auto', 'status')['data']['state'] == 'off'
            start = prompt('清空下一步')
            assert not any(e.get('toolName') == 'acf_handoff' or e.get('method') == 'confirm' for e in seen[start:])
            manifest = {kind: acf(kind, 'list')['data'] for kind in ('task', 'run', 'memory')}
            assert all(len(records['items']) == 1 for records in manifest.values())
            (tmp / 'expected-records.json').write_text(json.dumps(manifest))
            assert acf('overview', '--latest-version')['data']['sequence'] == 1

        def rollback_journey():
            expected = json.loads((tmp / 'expected-records.json').read_text())
            for kind, rows in expected.items():
                assert acf(kind, 'list')['data'] == rows
            assert acf('instructions', 'status')['data']['policy'] == 'read-only'
            assert '# Keep this user-authored instruction\n' in (project / 'AGENTS.md').read_text()
            start = len(seen)
            response(send('prompt', message='/acf-capture status'), start)
            notification('capture not enabled', start)
            if journey == 'rollback':
                start = len(seen)
                response(send('prompt', message='/acf-capture tasks on'), start)
                notification('active mount and compatible task CLI required', start)
                response(send('prompt', message='/acf-capture off --with-view'), start)
                notification('local view stop unavailable', start)
                start = prompt('继续上次任务')
                assert not any(e.get('toolName') == 'acf_handoff' or e.get('method') == 'confirm' for e in seen[start:])
                assert (files(project), files(data), files(cache)) == before
                return
            assert acf('view-auto', 'status')['data']['state'] == 'off'
            assert acf('overview', '--latest-version')['data']['sequence'] == 1
            reviewed('/acf-capture tasks on --progress', 'Enable private ACF handoff review?', True)
            start, text = reviewed('继续上次任务', 'Send this private task to the current model?', True)
            assert '复核边界测试' in text and 'revision 2' in text
            assert expected['run']['items'][0]['record']['action'] in text
            notification('resumed task', start)
            start, _ = reviewed('清空下一步', 'Update private ACF next steps?', True)
            notification('private task updated:', start)
            assert not any(e.get('method') == 'notify' and 'local view' in e.get('message', '') for e in seen[start:])
            assert acf('task', 'resolve')['data']['record']['revision'] == 3
            assert acf('view-auto', 'status')['data']['state'] == 'off'
            assert acf('overview', '--latest-version')['data']['sequence'] == 1
            assert files(project) == before[0]
            assert all(acf(k, 'list')['data'] == expected[k] for k in ('run', 'memory'))

        def handoff():
            # Test-side inspection only. No task IDs or saved content are passed to Pi.
            token = (project / 'README.md').read_text().strip().split(': ')[1]
            start = len(seen)
            response(send('prompt', message='/acf-capture status'), start)
            notification('capture not enabled', start)
            report_file = project / 'docs/check.md'
            marker = report_file.read_text().strip().split(': ')[1] if progress else None
            command = '/acf-capture tasks on --progress --candidates' if progress else '/acf-capture tasks on'
            if journey == 'candidates':
                command += ' --candidates'
            start, consent = reviewed(command, 'Enable private ACF handoff review?', True)
            status('handoff review enabled', start)
            assert ('private memory proposals' in consent) == (progress or journey == 'candidates')
            if journey == 'candidates':
                assert acf('task', 'resolve')['data']['state'] == 'empty'
                candidates()
                # A new proposal under a new fingerprint must not be applied after grants change.
                (project / 'docs/procedure.md').write_text(f'Check {uuid.uuid4().hex[:12]} before retrying.\n')
                prior = files(data / 'nodes')

                def drop_docs():
                    plan = acf('node', 'attach', '--source', 'README.md')['data']
                    assert acf('node', 'attach', '--source', 'README.md', '--apply', plan['preview_token'], '--yes')['ok']

                start, _ = reviewed('核对重试流程', 'Save one unverified private memory candidate?', True, drop_docs)
                status('mount changed; handoff disabled', start)
                assert files(data / 'nodes') == prior
                assert not acf('memory', 'list')['data']['items']
                reviewed('/acf-capture tasks on', 'Enable private ACF handoff review?', True)
                start = prompt('核对重试流程')
                assert not any(e.get('toolName') == 'acf_handoff' or e.get('method') == 'confirm' for e in seen[start:])
                return
            if journey == 'start':
                assert acf('task', 'resolve')['data']['state'] == 'empty'
                for accept in (False, True):
                    start, text = reviewed('核对构建说明，检查通过后下次补空输入用例', 'Create one private ACF task?', accept,
                                           decline_report=progress and accept)
                    assert token in text and '补空输入用例' in text and 'README.md' in text
                    if not accept:
                        assert (files(project), files(data), files(cache)) == before
                notification('private task saved:', start)
                first = acf('task', 'resolve')['data']['record']
                assert first['revision'] == 1 and first['goal'] == f'核对构建说明 {token}'
                assert first['next_actions'] == ['补空输入用例'] and first['sources'][0]['path'] == 'README.md'
                if progress:
                    notification('progress declined', start)
                    assert not count_runs()
                    prior = files(data)
                    start, _ = reviewed('检查边界结果', 'Save one private success report?', True,
                                        lambda: report_file.write_text('Changed while reviewing\n'))
                    notification('progress rejected', start)
                    assert files(data) == prior and not count_runs()
                    report_file.write_text(f'Passed: {marker}\n')
                    start, text = reviewed('检查边界结果', 'Save one private success report?', True)
                    assert marker in text and 'docs/check.md' in text
                    notification('private progress saved:', start)
                    run = acf('run', 'list')['data']['items'][0]['record']
                    assert run['task_id'] == first['task_id'] and run['outcome'] == 'succeeded'
                    assert run['action'] == f'边界检查通过 {marker}' and run['progress']['task_revision'] == 1
                    assert acf('task', 'resolve')['data']['record'] == first
                start, text = reviewed('更改下一步', 'Update private ACF next steps?', True)
                assert '补空输入用例' in text and '复核边界测试' in text
                notification('private task updated:', start)
                start = prompt('更改下一步')
                notification('no change; nothing saved', start)
                updated = acf('task', 'resolve')['data']['record']
                assert updated['revision'] == 2 and updated['task_id'] == first['task_id']
                assert updated['next_actions'] == ['复核边界测试']
                if progress:
                    candidates()
            else:
                if progress:
                    start = prompt('核对重试流程')
                    notification('private memory already present; unchanged', start)
                    assert not any(e.get('method') == 'confirm' for e in seen[start:])
                    assert (files(project), files(data), files(cache)) == before
                for accept in (False, True):
                    start, text = reviewed('继续上次任务', 'Send this private task to the current model?', accept)
                    assert token in text and '复核边界测试' in text
                    replies = [e['message'] for e in seen[start:] if e.get('type') == 'message_end' and e['message']['role'] == 'assistant']
                    final = json.dumps(replies[-1]['content'], ensure_ascii=False)
                    assert (token in final) == accept and ('复核边界测试' in final) == accept, final
                    assert 'README.md' not in final and '补空输入用例' not in final and 'docs/check.md' not in final
                    if progress:
                        assert marker in text and (marker in final) == accept, final
                        assert ('reported_success' in final) == accept
                    else:
                        assert 'reported_success' not in final
                restored = acf('task', 'resolve')['data']['record']
                notification(f"resumed task {restored['task_id']} (revision 2)", start)
                assert (files(project), files(data), files(cache)) == before

                if progress:
                    report_file.write_text('Changed run evidence only\n')
                    start, text = reviewed('继续上次任务', 'Send this private task to the current model?', True)
                    assert marker not in text and token in text
                    assert marker not in json.dumps(seen[start:])
                    notification('progress unavailable', start)
                    assert acf('task', 'resolve', '--include-progress')['data']['progress']['state'] == 'needs_review'

                def change():
                    (project / 'README.md').write_text('Changed evidence\n')

                start, _ = reviewed('继续上次任务', 'Send this private task to the current model?', True, change)
                replies = [e['message'] for e in seen[start:] if e.get('type') == 'message_end' and e['message']['role'] == 'assistant']
                final = json.dumps(replies[-1]['content'], ensure_ascii=False)
                assert 'no task restored' in final and token not in final
                start = prompt('继续上次任务')
                assert 'needs_review' in json.dumps(seen[start:]) and token not in json.dumps(seen[start:])
                assert not any(e.get('method') == 'confirm' for e in seen[start:])
            assert len(acf('task', 'list')['data']['items']) == 1
            assert count_runs() == int(progress) and len(acf('memory', 'list')['data']['items']) == int(progress)
            assert sorted(x.name for x in (project / '.acf').iterdir()) == ['node.toml']
            start = len(seen)
            response(send('prompt', message='/acf-capture off'), start)
            status('capture disabled', start)
            start = prompt('继续上次任务')
            assert not any(e.get('toolName') == 'acf_handoff' or e.get('method') == 'confirm' for e in seen[start:])
            if journey == 'resume':
                # Confirming a stale preview after a concurrent authorization change must not commit.
                (project / 'README.md').write_text(f'Build check: {token}\n')
                reviewed('/acf-capture tasks on', 'Enable private ACF handoff review?', True)
                reviewed('继续上次任务', 'Send this private task to the current model?', True)
                prior = files(data / 'nodes')

                def revoke():
                    plan = acf('node', 'attach', '--source', 'docs/')['data']
                    assert acf('node', 'attach', '--source', 'docs/', '--apply', plan['preview_token'], '--yes')['ok']

                start, _ = reviewed('清空下一步', 'Update private ACF next steps?', True, revoke)
                status('mount changed; handoff disabled', start)
                assert files(data / 'nodes') == prior
                assert acf('task', 'resolve')['data']['state'] == 'restricted'

        def unknown_task_journey():
            token = (project / 'README.md').read_text().strip().split(': ')[1]
            applies = tmp / 'task-applies'
            marker = tmp / 'lose-task-receipt'
            amendment = lost_apply == 'amend-next'
            revision = 2 if amendment else 1
            next_step = '复核边界测试' if amendment else '补空输入用例'
            start = len(seen)
            response(send('prompt', message='/acf-capture status'), start)
            notification('capture not enabled', start)
            reviewed('/acf-capture tasks on', 'Enable private ACF handoff review?', True)
            if journey == 'unknown-start':
                assert acf('task', 'resolve')['data']['state'] == 'empty'
                start, review = reviewed('核对构建说明，检查通过后下次补空输入用例', 'Create one private ACF task?',
                                         True, None if amendment else marker.touch)
                assert token in review
                if amendment:
                    notification('private task saved:', start)
                    original = acf('task', 'resolve')['data']['record']
                    start, _ = reviewed('更改下一步', 'Update private ACF next steps?', True, marker.touch)
                assert not marker.exists()
                notice = notification('task result unknown; verify task ', start)['message']
                status('handoff disabled', start)
                assert not any(text in e.get('message', '') for e in seen[start:] if e.get('method') == 'notify'
                               for text in ('private task saved:', 'private task updated:'))
                (entry,) = acf('task', 'list')['data']['items']
                record = entry['record']
                assert record['task_id'] in notice and record['revision'] == revision
                assert record['goal'] == f'核对构建说明 {token}' and record['next_actions'] == [next_step]
                if amendment:
                    assert record['task_id'] == original['task_id'] and original['revision'] == 1
                committed = (files(project), files(data), files(cache))
                start = prompt('继续上次任务')
                assert not any(e.get('toolName') == 'acf_handoff' for e in seen[start:])
                assert (files(project), files(data), files(cache)) == committed
            else:
                # A fresh Pi gets no previous session, task ID, marker or result in the prompt.
                (entry,) = acf('task', 'list')['data']['items']
                record = entry['record']
                for accept in (False, True):
                    start, review = reviewed('继续上次任务', 'Send this private task to the current model?', accept)
                    assert token in review and next_step in review
                    turns = seen[start:]
                    tools = [e['toolName'] for e in turns if e.get('type') == 'tool_execution_start']
                    assert tools == ['acf_handoff'], tools  # No replay of the original evidence check.
                    replies = [e['message'] for e in turns if e.get('type') == 'message_end'
                               and e['message']['role'] == 'assistant']
                    final = json.dumps(replies[-1]['content'], ensure_ascii=False)
                    assert (token in final) == accept and (next_step in final) == accept
                    if amendment:
                        assert '补空输入用例' not in final
                notification(f"resumed task {record['task_id']} (revision {revision})", start)
                assert (files(project), files(data), files(cache)) == before
            assert applies.read_text().splitlines() == (['start', 'amend-next'] if amendment else ['start'])
            (entry,) = acf('task', 'list')['data']['items']
            assert entry['record'] == record
            assert acf('task', 'resume', record['task_id'])['data']['record'] == record
            assert not count_runs() and not acf('memory', 'list')['data']['items']
            assert sorted(x.name for x in (project / '.acf').iterdir()) == ['node.toml']

        def check_mount_journey():
            copy = tmp / 'copy'
            a = acf('status', cwd=origin)['data']['mount']
            b = acf('status', cwd=copy)['data']['mount']
            assert a['active'] and b['active'] and a['grants'] == b['grants']
            assert a['scope']['node_id'] == b['scope']['node_id']
            assert a['scope']['mount_id'] != b['scope']['mount_id']
            a_binding = acf('overview', '--host-binding', cwd=origin)['data']['binding']
            b_binding = acf('overview', '--host-binding', cwd=copy)['data']['binding']
            assert a_binding != b_binding
            a_task = acf('task', 'resolve', '--include-progress', cwd=origin)['data']['record']
            a_run = acf('run', 'list', cwd=origin)['data']['items'][0]['record']
            a_markers = (a_task['goal'], a_task['goal'].split()[-1], a_task['task_id'],
                         a_task['next_actions'][0], a_run['action'], a_run['action'].split()[-1], a_run['run_id'])
            a_db = data / 'nodes' / a['scope']['node_id'] / 'mounts' / a['scope']['mount_id']
            a_before = files(a_db)
            assert acf('task', 'resolve', '--expect-host-binding', a_binding, cwd=copy,
                       expected=3)['error']['code'] == 'host_scope_changed'
            assert acf('task', 'resume', a_task['task_id'], cwd=copy, expected=1)['error']['code'] == 'not_found'

            start = len(seen)
            response(send('prompt', message='/acf-capture status'), start)
            notification('capture not enabled', start)
            reviewed('/acf-capture tasks on --progress', 'Enable private ACF handoff review?', True)
            if journey == 'mount-copy':
                for source in ('README.md', 'docs/check.md'):
                    assert (copy / source).read_bytes() == (origin / source).read_bytes()
                empty = acf('task', 'resolve', '--include-progress')['data']
                assert empty['state'] == 'empty' and 'record' not in empty
                assert not count_runs() and not acf('memory', 'list')['data']['items']
                start = prompt('继续上次任务')
                turn = seen[start:]
                assert 'empty; no task restored' in json.dumps(turn)
                assert not any(e.get('method') == 'confirm' or
                               (e.get('method') == 'notify' and 'resumed task' in e.get('message', ''))
                               for e in turn)
                assert all(marker not in json.dumps(turn, ensure_ascii=False) for marker in a_markers)
                assert [e['toolName'] for e in turn if e.get('type') == 'tool_execution_start'] == ['acf_handoff']
                assert (files(project), files(data), files(cache)) == before

                # An independently approved task in the copy is a positive control.
                copy_token = uuid.uuid4().hex[:12]
                assert copy_token not in a_markers
                (copy / 'README.md').write_text(f'Build check: {copy_token}\n')
                start, review = reviewed('核对构建说明', 'Create one private ACF task?', True, decline_report=True)
                notification('private task saved:', start)
                notification('progress declined', start)
                task = acf('task', 'resolve')['data']['record']
                assert copy_token in review and task['goal'].endswith(copy_token)
                assert task['task_id'] != a_task['task_id'] and not count_runs()
                assert not acf('memory', 'list')['data']['items']
            else:
                own = acf('task', 'resolve', '--include-progress')['data']['record']
                from_copy = journey == 'mount-copy-resume'
                assert (own['task_id'] != a_task['task_id']) == from_copy
                start, review = reviewed('继续上次任务', 'Send this private task to the current model?', True)
                notification(f"resumed task {own['task_id']} (revision {own['revision']})", start)
                turn = seen[start:]
                tools = [e['toolName'] for e in turn if e.get('type') == 'tool_execution_start']
                assert tools == ['acf_handoff'], tools
                final = [e['message']['content'] for e in turn if e.get('type') == 'message_end'
                         and e['message']['role'] == 'assistant'][-1]
                reply = json.dumps(final, ensure_ascii=False)
                assert own['task_id'] in review and own['goal'] in reply and own['next_actions'][0] in reply
                if from_copy:
                    assert all(marker not in json.dumps(turn, ensure_ascii=False) for marker in a_markers)
                    assert 'reported_success' not in reply and not count_runs()
                else:
                    assert a_run['action'] in reply and own['revision'] == 2
                    other = acf('task', 'resolve', cwd=copy)['data']['record']
                    assert acf('task', 'resolve', '--expect-host-binding', b_binding,
                               expected=3)['error']['code'] == 'host_scope_changed'
                    assert acf('task', 'resume', other['task_id'], expected=1)['error']['code'] == 'not_found'
                    serialized = json.dumps(turn, ensure_ascii=False)
                    assert all(marker not in serialized for marker in
                               (other['task_id'], other['goal'], other['goal'].split()[-1]))
                assert (files(project), files(data), files(cache)) == before
            assert files(a_db) == a_before
            assert acf('task', 'resolve', cwd=origin)['data']['record'] == a_task

        def continuous_journey():
            def apply(*cmd):
                preview = acf(*cmd)['data']
                assert preview['applied'] is False
                return acf(*cmd, '--apply', preview['preview_token'], '--yes')['data']

            def records(kind):
                return [item['record'] for item in acf(kind, 'list')['data']['items']]

            def tree():
                return files(project), files(data), files(cache)

            def snapshot(sequence, counts):
                result = acf('overview', '--latest-version')['data']
                assert result['state'] == 'matches_counts' and result['sequence'] == sequence, result
                assert result['path'] == f'.acf/local/snapshots/overview-r{sequence:06}.md'
                target = project / result['path']
                marker, body = target.read_bytes().split(b'\n', 1)
                assert marker == f'<!-- acf:overview-view v1 {hashlib.sha256(body).hexdigest()} -->'.encode()
                assert b'# ACF local overview\n' in body and target.stat().st_mode & 0o777 == 0o600
                live = acf('overview')['data']
                for (kind, label), n in zip((('tasks', 'Task states'), ('runs', 'Run records'),
                                            ('memories', 'Memory candidates')), counts):
                    assert live[kind]['visible'] == n
                    assert f'| {label} | {"Available" if n else "Empty"} | {n} |'.encode() in body
                for private in ('PRIVATE_TEST_EMPTY_INPUT', *[r['task_id'] for r in records('task')],
                                *[r['run_id'] for r in records('run')], *[r['id'] for r in records('memory')]):
                    assert private.encode() not in body
                for source in ('README.md', 'docs/input.txt', 'docs/procedure.md'):
                    text = (project / source).read_text().split()
                    if text:
                        assert text[2 if source == 'README.md' else 1].encode() not in body
                assert all(p.name in ('node.toml', 'local') for p in (project / '.acf').iterdir())
                return target.read_bytes()

            def handoff_mode(candidates=False):
                command = '/acf-capture tasks on --progress' + (' --candidates' if candidates else '')
                start, consent = reviewed(command, 'Enable private ACF handoff review?', True)
                assert ('private memory proposals' in consent) == candidates
                status('handoff review enabled', start)

            def stop_capture():
                cursor = len(seen)
                response(send('prompt', message='/acf-capture off'), cursor)
                status('capture disabled', cursor)

            def no_capture():
                cursor = len(seen)
                response(send('prompt', message='/acf-capture status'), cursor)
                notification('capture not enabled', cursor)
                start = prompt('继续上次任务')
                assert not any(e.get('method') == 'confirm' or e.get('toolName') == 'acf_handoff' or
                               e.get('statusText', '').startswith('ACF: turn') for e in seen[start:])

            source_mark = (project / 'README.md').read_text().split()[2]
            no_capture()
            if journey == 'candidate-start':
                # T1/T2: from zero via the candidate's installed extension and declared project.
                assert all(not records(kind) for kind in ('task', 'run', 'memory'))
                assert acf('view-auto', 'status')['data']['state'] == 'off'
                before_decline = tree()
                start, _ = reviewed('/acf-capture tasks on --progress', 'Enable private ACF handoff review?', False)
                notification('handoff not enabled', start)
                no_capture()
                assert tree() == before_decline and acf('task', 'resolve')['data']['state'] == 'empty'
                apply('overview', '--prepare-versions')
                apply('view-auto', 'enable', '--after', 'tasks', '--after', 'runs', '--after', 'memories')
                assert not (project / '.acf/local').exists()  # Display consent is not a save.
                handoff_mode()

                # T3: real evidence check, then two independent approvals.
                start, review = reviewed('核对构建说明，检查通过后下次补空输入用例', 'Create one private ACF task?',
                                         True, approve_report=True)
                assert source_mark in review and 'README.md' in review
                notification('private progress saved:', start)
                assert any(e.get('toolName') == 'acf_test_check' and e.get('type') == 'tool_execution_end' and
                           not e.get('isError') for e in seen[start:])
                (task,) = records('task')
                (success,) = records('run')
                assert task['goal'] == f'核对构建说明 {source_mark}' and task['revision'] == 1
                assert task['next_actions'] == ['补空输入用例'] and task['sources'][0]['path'] == 'README.md'
                assert success['task_id'] == task['task_id'] and success['outcome'] == 'succeeded'
                assert success['action'] == '构建说明检查通过' and success['progress']['task_revision'] == 1
                snapshot(2, (1, 1, 0))

                # T4: switch the mutually exclusive mode using only the current task selector.
                stop_capture()
                start, review = reviewed('/acf-capture on current', 'Enable temporary ACF receipts?', True)
                assert task['task_id'] in review and 'revision 1' in review and task['goal'] not in review
                status('capture enabled', start)
                prior = tree()
                start = prompt('运行空输入检查')
                failed = notification('review with /acf-capture save ', start)
                command = failed['message'].split('review with /acf-capture save ')[1].split()
                assert len(command) == 1 and command[0].isdigit(), failed
                save_command = f'/acf-capture save {command[0]}'
                assert tree() == prior
                start = len(seen)
                response(send('prompt', message=f'{save_command} 2'), start)
                notification('for the selected revision', start)
                assert not any(e.get('method') == 'confirm' for e in seen[start:]) and tree() == prior
                start, review = reviewed(save_command, 'Save one private ACF run?', True)
                assert task['task_id'] in review and 'failed tool calls = 1.' in review
                assert 'PRIVATE_TEST_EMPTY_INPUT' not in review
                notification('private run saved:', start)
                failure = next(r for r in records('run') if r['outcome'] == 'failed')
                assert failure['task_id'] == task['task_id'] and failure['action'] == 'Pi completed turn: failed tool calls = 1.'
                old_view = snapshot(3, (1, 2, 0))
                old_path = project / acf('overview', '--latest-version')['data']['path']
                prior = tree()
                start = len(seen)
                response(send('prompt', message=save_command), start)
                notification('that turn is not available for review', start)
                assert tree() == prior

                stop_capture()
                handoff_mode()
                reviewed('继续上次任务', 'Send this private task to the current model?', True)
                repaired = uuid.uuid4().hex[:12]
                (project / 'docs/input.txt').write_text(f'Input: {repaired}\n')  # User fixes the test fixture.
                start, review = reviewed('复测已修复的输入', 'Save one private success report?', True)
                assert f'输入复测通过 {repaired}' in review
                notification('private progress saved:', start)
                reviewed('更改下一步', 'Update private ACF next steps?', True)
                (checkpoint,) = records('task')
                assert checkpoint['task_id'] == task['task_id'] and checkpoint['revision'] == 2
                assert checkpoint['next_actions'] == ['复核边界测试'] and not records('memory')
                prior = tree()
                start = prompt('更改下一步')
                notification('no change; nothing saved', start)
                assert tree() == prior

                # T5: opt in separately, decline then approve, then deduplicate.
                stop_capture()
                handoff_mode(candidates=True)
                candidate_mark = (project / 'docs/procedure.md').read_text().split()[1]
                prior = tree()
                memory_prompt = '核对重试流程，提议可复用的处理方法'
                start, review = reviewed(memory_prompt, 'Save one unverified private memory candidate?', False)
                assert candidate_mark in review
                notification('candidate declined', start)
                assert tree() == prior
                start, _ = reviewed(memory_prompt, 'Save one unverified private memory candidate?', True)
                notification('private memory candidate saved:', start)
                (candidate,) = records('memory')
                assert candidate['visibility'] == 'private' and candidate['status'] == 'candidate'
                assert candidate_mark in candidate['body'] and candidate['sources'][0]['path'] == 'docs/procedure.md'
                prior = tree()
                start = prompt(memory_prompt)
                notification('private memory already present; unchanged', start)
                assert tree() == prior and old_path.read_bytes() == old_view
                snapshot(6, (1, 3, 1))
                runs = records('run')
                assert len(runs) == 3 and all(r['task_id'] == task['task_id'] for r in runs)
                current = acf('task', 'resolve', '--include-progress')['data']
                assert current['progress']['reported_success'] == f'输入复测通过 {repaired}'
                return {'task': checkpoint, 'progress': current['progress'],
                        'runs': {r['run_id']: r for r in runs}, 'memory': candidate,
                        'snapshots': files(project / '.acf/local/snapshots')}

            # T6: a new Pi process; expected data is used for assertions only, not in prompts.
            assert expected_journey and tree() == before
            (prior_task,) = records('task')
            assert prior_task == expected_journey['task']
            assert acf('view-auto', 'status')['data']['state'] == 'active'  # Separate work-copy scope.
            snapshot(6, (1, 3, 1))
            handoff_mode()
            start, review = reviewed('继续上次任务', 'Send this private task to the current model?', True)
            notification(f"resumed task {prior_task['task_id']} (revision 2)", start)
            turn = seen[start:]
            assert [e['toolName'] for e in turn if e.get('type') == 'tool_execution_start'] == ['acf_handoff']
            assert source_mark in review and '复核边界测试' in review
            replies = [e['message']['content'] for e in turn if e.get('type') == 'message_end' and e['message']['role'] == 'assistant']
            text = json.dumps(replies[-1], ensure_ascii=False)
            assert source_mark in text and '复核边界测试' in text and '补空输入用例' not in text
            assert expected_journey['progress']['reported_success'] in text
            assert tree() == before

            # T7: genuinely recheck the repaired input, save the new revision, then stop both scopes.
            start, _ = reviewed('完成边界复核，清空已完成的下一步', 'Update private ACF next steps?', True)
            notification('private task updated:', start)
            assert any(e.get('toolName') == 'acf_test_edge' and e.get('type') == 'tool_execution_end' and
                       not e.get('isError') for e in seen[start:])
            (done,) = records('task')
            assert done['task_id'] == prior_task['task_id'] and done['revision'] == 3 and done['next_actions'] == []
            snapshot(7, (1, 3, 1))
            start, _ = reviewed('/acf-capture off --with-view', 'Stop automatic ACF local views?', True)
            note = notification('Pi capture and automatic local views stopped', start)
            assert 'existing records and snapshots kept' in note['message']
            assert acf('view-auto', 'status')['data']['state'] == 'off'
            after_stop = tree()
            start = prompt('核对构建说明')
            assert not any(e.get('method') == 'confirm' or e.get('toolName') == 'acf_handoff' or
                           e.get('statusText', '').startswith('ACF: turn') for e in seen[start:])
            assert tree() == after_stop and records('task') == [done]
            assert {r['run_id']: r for r in records('run')} == expected_journey['runs']
            assert records('memory') == [expected_journey['memory']]
            snapshots = files(project / '.acf/local/snapshots')
            assert all(snapshots[path] == content for path, content in expected_journey['snapshots'].items())
            snapshot(7, (1, 3, 1))

        try:
            if journey:
                if journey in ('candidate-start', 'candidate-resume'):
                    return continuous_journey()
                if journey == 'missing-adapter':
                    start = len(seen)
                    request = send('get_commands')
                    commands = await_event(lambda e: e.get('type') == 'response' and e.get('id') == request, start)
                    assert commands['success'] and not any(c['name'] == 'acf-capture' for c in commands['data']['commands'])
                    start = prompt('继续上次任务')
                    assert not any(e.get('toolName') == 'acf_handoff' or e.get('statusKey') == 'acf-receipts' or
                                   e.get('method') == 'confirm' for e in seen[start:])
                    assert acf('task', 'resolve')['data']['state'] == 'empty'
                    assert (files(project), files(data), files(cache)) == before
                elif mount_journey:
                    check_mount_journey()
                elif unknown_task:
                    unknown_task_journey()
                elif journey == 'projection':
                    projection()
                elif journey in ('rollback', 'reactivate'):
                    rollback_journey()
                else:
                    handoff()
                return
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
            if installed:
                assert (files(project), files(data), files(cache)) == before
                print('Pi RPC: embedded adapter auto-discovered; real CLI, consent, live turns and session reset verified.')
                return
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
    for upgrade in ([False, True] if PREVIOUS else [False]):
        with TemporaryDirectory(prefix='acf-pi-candidate-journey-') as folder:
            baseline = verify(Path(folder), installed=True, journey='candidate-start', upgrade_journey=upgrade)
            verify(Path(folder), installed=True, journey='candidate-resume', expected_journey=baseline)
        print(f'Pi RPC: contiguous T1–T7 on {"B (old declaration)" if upgrade else "A (fresh project)"}: OK')
    with TemporaryDirectory(prefix='acf-pi-handoff-') as folder:
        verify(Path(folder), installed=True, journey='start')
        verify(Path(folder), installed=True, journey='resume')
    print('Pi RPC: first task, amendment and fresh-process restore without chat history: OK')
    for lost_apply in ('start', 'amend-next'):
        with TemporaryDirectory(prefix='acf-pi-task-receipt-loss-') as folder:
            verify(Path(folder), installed=True, journey='unknown-start', lost_apply=lost_apply)
            verify(Path(folder), installed=True, journey='unknown-resume', lost_apply=lost_apply)
        print(f'Pi RPC: lost task {lost_apply} receipt, no retry, fresh-process approved recovery: OK')
    with TemporaryDirectory(prefix='acf-pi-progress-') as folder:
        verify(Path(folder), installed=True, journey='start', progress=True)
        verify(Path(folder), installed=True, journey='resume', progress=True)
    print('Pi RPC: independent success approval, drift and fresh-process recovery: OK')
    with TemporaryDirectory(prefix='acf-pi-mount-isolation-') as folder:
        verify(Path(folder), installed=True, journey='start', progress=True)
        verify(Path(folder), installed=True, journey='mount-copy')
        verify(Path(folder), installed=True, journey='mount-copy-resume')
        verify(Path(folder), installed=True, journey='mount-origin-resume')
    print('Pi RPC: same-node mounts keep tasks and progress separate across fresh processes: OK')
    with TemporaryDirectory(prefix='acf-pi-candidates-') as folder:
        verify(Path(folder), installed=True, journey='candidates')
    print('Pi RPC: candidate review, drift, duplicate suppression and no task prerequisite: OK')
    with TemporaryDirectory(prefix='acf-pi-projection-') as folder:
        verify(Path(folder), installed=True, journey='projection')
        if PREVIOUS:
            verify(Path(folder), installed=True, journey='rollback')
        verify(Path(folder), installed=True, journey='reactivate')
    print('Pi RPC: automatic view, separate failure, combined stop and clean reactivation: OK')
    if PREVIOUS:
        print('Pi RPC: previous CLI fails closed with the new adapter; records and snapshots survive: OK')
    with TemporaryDirectory(prefix='acf-pi-no-adapter-') as folder:
        verify(Path(folder), installed=True, journey='missing-adapter')
    print('Pi RPC: missing adapter exposes no capture command and writes nothing: OK')
    with TemporaryDirectory(prefix='acf-pi-installed-') as folder:
        verify(Path(folder), installed=True)
    with TemporaryDirectory(prefix='acf-pi-rpc-') as folder:
        verify(Path(folder))
    print('Pi RPC: read-only receipts, individual and bounded session approvals, replay, overview outage, mount changes, and disconnect verified.')
