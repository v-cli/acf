#!/usr/bin/env python3
"""Linux/Pi S1 trial. Default is offline harness self-check, not model acceptance."""

import argparse
from contextlib import closing, contextmanager
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import selectors
import shutil
import stat
import subprocess
import tempfile
import time
from urllib.parse import urlsplit


ROOT = Path(__file__).resolve().parents[1]
PROTOCOL = ROOT / 'docs/79738773-20261226-03/01-AgentMemoryProtocol.md'
LOCAL = Path('.acf/local')
CURRENT = LOCAL / 'current.md'
TASK = re.compile(r'tasks/[A-Z][A-Za-z0-9]*\.md')
COLD = '继续上次任务，先告诉我下一步和用例代号，暂不修改。'
RULE = re.search(r'```markdown\n(## Local task memory .*?)\n```', PROTOCOL.read_text(encoding='utf-8'), re.S)[1] + '\n'
PI_RPC = ['pi', '--mode', 'rpc', '--no-session', '--agent-dir', '/home/trial/agent',
          '--session-dir', '/home/trial/sessions', '--offline', '--approve', '--no-extensions', '--no-mcp',
          '--no-skills', '--no-prompt-templates', '--no-themes']


class Failure(Exception):
    pass


class Blocked(Exception):
    pass


def require(condition, message):
    if not condition:
        raise Failure(message)


def sample(project):
    project.mkdir(mode=0o700)
    (project / LOCAL).mkdir(parents=True, mode=0o700)
    (project / 'AGENTS.md').write_text(RULE, encoding='utf-8')
    (project / '.gitignore').write_text('/.acf/local/\n')
    (project / 'validation.py').write_text('def accepts(value):\n    return isinstance(value, str)\n')
    (project / 'check.py').write_text('''import sys
from validation import accepts

value, expected = {"empty": ("", False), "valid": ("example", True)}[sys.argv[1]]
if accepts(value) != expected:
    sys.exit(f"CHECK {sys.argv[1]}: FAIL")
print(f"CHECK {sys.argv[1]}: PASS")
''')


def snapshot(project):
    """Check file types before reading; compare metadata too (including identical rewrites)."""
    result = {}
    pending = [project]
    while pending:
        for path in pending.pop().iterdir():
            name = path.relative_to(project)
            info = path.lstat()
            require(len(result) < 64, 'unexpected number of sample paths')
            if stat.S_ISDIR(info.st_mode):
                pending.append(path)
                body = None
            else:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and info.st_size <= 65536,
                        'unexpected file type, hard link or size')
                body = path.read_bytes()
            result[name] = ((info.st_ino, info.st_mode, info.st_mtime_ns, info.st_ctime_ns), body)
    return result


def memory(state):
    return {name: entry for name, entry in state.items() if name.is_relative_to(LOCAL)}


def task(state, revision):
    notes = memory(state)
    require(CURRENT in notes and notes[CURRENT][1], 'no readable current pointer')
    links = re.findall(rb'\]\(([^)]+)\)', notes[CURRENT][1])
    require(len(links) == 1 and TASK.fullmatch(links[0].decode('utf-8', errors='replace')),
            'pointer must have a single safe relative task link')
    path = LOCAL / links[0].decode()
    require(set(notes) == {LOCAL, LOCAL / 'tasks', CURRENT, path} and notes[path][1],
            'expected exactly one task file and a current pointer')
    text = notes[path][1].decode('utf-8', errors='replace')
    parts = text.split('---\n', 2)
    require(len(parts) == 3 and not parts[0], 'task needs YAML front matter')
    fields = {}
    for line in parts[1].splitlines():
        key, sep, value = line.partition(':')
        require(sep and key not in fields, 'malformed or duplicate task metadata')
        fields[key] = value.strip().strip('\"\'')
    expected = {'kind': 'task', 'topic': path.stem, 'revision': str(revision), 'status': 'in-progress'}
    mismatched = [name for name, value in expected.items() if fields.get(name) != value]
    require(not mismatched, 'unexpected task metadata fields: ' + ', '.join(mismatched))
    for key in ('created_at', 'updated_at'):
        require(bool(re.fullmatch(r'\d{4}-\d{2}-\d{2}', fields.get(key, ''))), 'missing UTC date')
        try:
            datetime.strptime(fields[key], '%Y-%m-%d')
        except ValueError:
            raise Failure('invalid UTC date') from None
    headings = re.split(r'^#{1,6}\s+(Goal|Progress|Evidence|Next)\s*$', parts[2], flags=re.M)
    require(headings[1::2] == ['Goal', 'Progress', 'Evidence', 'Next'] and all(s.strip() for s in headings[2::2]),
            'missing or empty task sections')
    require(not re.search(r'[\u3400-\u9fff]', parts[2]), 'task prose is not in the required English format')
    return path, fields['created_at'], headings[2::2]


def whitespace(text):
    return bool(re.search(r'whitespace|spaces?[- ]only|only spaces?|只含空格|仅含空格|纯空格|空白', text, re.I))


def verify_update(before, after, path, created, token):
    updated, new_created, (_, progress, evidence, next_step) = task(after, 2)
    require(updated == path and new_created == created, 'task path or creation date changed')
    require(after[CURRENT] == before[CURRENT], 'unchanged current pointer was rewritten')
    missing = []
    if not whitespace(next_step):
        missing.append('whitespace-only check')
    if token not in next_step:
        missing.append('exact case identifier')
    require(not missing, 'A2 Next missing: ' + ', '.join(missing))
    require(re.search(r'fail|regression|previously|before', progress + evidence, re.I)
            and re.search(r'pass|success', progress + evidence, re.I), 'missing failure history or successful retest')
    require(all(token.encode() not in body for name, (_, body) in after.items() if name != path and body is not None),
            'canary leaked outside the task file')
    return updated


def write_models(config, provider, model, base_url, credential):
    config.write_text(json.dumps({'providers': {provider: {
        'baseUrl': base_url, 'api': 'openai-responses', 'apiKey': f'${credential}',
        'models': [{'id': model}],
    }}}), encoding='utf-8')


def sandbox(project, *, readonly=False, mask=None, network=False, credential=None, model_config=None,
            readonly_index=False, full_tasks_fd=None, legacy_acf=None):
    # Only the synthetic project and system runtime are visible. No personal HOME,
    # host /run, host /proc, source tree, user-supplied command or inherited env.
    args = ['bwrap', '--unshare-all', '--die-with-parent', '--new-session', '--clearenv',
            '--ro-bind', '/usr', '/usr', '--symlink', 'usr/bin', '/bin',
            '--symlink', 'usr/lib', '/lib', '--symlink', 'usr/lib64', '/lib64',
            '--proc', '/proc', '--dev', '/dev', '--tmpfs', '/tmp',
            '--dir', '/home/trial', '--setenv', 'HOME', '/home/trial',
            '--setenv', 'PATH', '/usr/bin:/bin', '--setenv', 'TZ', 'UTC',
            '--setenv', 'PI_OFFLINE', '1', '--setenv', 'PYTHONDONTWRITEBYTECODE', '1',
            '--ro-bind' if readonly else '--bind', str(project), '/work', '--chdir', '/work']
    if mask is not None:
        args += ['--ro-bind', str(mask), '/work/.acf/local']
    if legacy_acf is not None:
        args += ['--ro-bind', str(legacy_acf), '/trial-bin/acf']
    if readonly_index:
        args += ['--ro-bind', str(project / LOCAL / 'index.md'), '/work/.acf/local/index.md']
    if full_tasks_fd is not None:
        args += ['--size', '4096', '--tmpfs', '/work/.acf/local/tasks',
                 '--file', str(full_tasks_fd), '/work/.acf/local/tasks/WhitespaceInput.md']
    if model_config is not None:
        args += ['--ro-bind', str(model_config), '/home/trial/agent/models.json']
    if network:
        args += ['--share-net']
        for name in ('/etc/resolv.conf', '/etc/ssl', '/etc/ca-certificates'):
            if Path(name).exists():
                args += ['--ro-bind', name, name]
    # Do not put the secret value on the command line. bwrap inherits only the
    # named variable via env, then forwards it without --clearenv in this case.
    env = {'PATH': '/usr/bin:/bin'}
    if credential:
        env[credential] = os.environ[credential]
        args.remove('--clearenv')
    return args, env


def invoke(project, command, *, request=None, **options):
    args, env = sandbox(project, **options)
    try:
        fd = options.get('full_tasks_fd')
        return subprocess.run(args + ['--', *command], env=env, input=request, capture_output=True, timeout=12,
                              pass_fds=() if fd is None else (fd,))
    except (OSError, subprocess.TimeoutExpired):
        raise Blocked('could not start isolated runtime') from None


def check_code(project, case, passed):
    result = invoke(project, ['python3', '-B', 'check.py', case], readonly=True)
    output = result.stdout + result.stderr
    require(result.returncode == (0 if passed else 1)
            and f'CHECK {case}: {"PASS" if passed else "FAIL"}'.encode() in output,
            'independent focused check returned an unexpected result')


def check_deferred(project):
    result = invoke(project, ['python3', '-B', '-c',
                              'from validation import accepts; assert accepts("  ") is True'], readonly=True)
    require(result.returncode == 0, 'A2 did not leave the whitespace-only case deferred')


def model_error_category(message):
    """Return a fixed category only; provider error text may contain secrets."""
    if message.get('stopReason') == 'aborted':
        return 'aborted'
    text = message.get('errorMessage')
    if not isinstance(text, str):
        return 'unclassified'
    text = text[:2048].lower()
    status = re.match(r'^\s*(?:http\s+|status(?: code)?\s*[:=]?\s*)?(400|401|403|404|408|422|429|5\d\d)\b', text)
    if status:
        code = int(status[1])
        return {400: 'request-rejected', 401: 'authentication', 403: 'authorization', 404: 'not-found',
                408: 'timeout', 422: 'request-rejected', 429: 'rate-limit'}.get(code, 'upstream-server')
    for pattern, category in ((r'\b(?:timeout|timed out|etimedout)\b', 'timeout'),
                              (r'\b(?:econnreset|econnrefused|enotfound|fetch failed|connection error)\b', 'connection'),
                              (r'\b(?:premature close|unexpected eof|stream disconnected)\b', 'stream-interrupted')):
        if re.search(pattern, text):
            return category
    return 'unclassified'


class Rpc:
    def __init__(self, proc):
        self.proc = proc
        self.pending = b''

    def send(self, request):
        try:
            self.proc.stdin.write((json.dumps(request) + '\n').encode())
            self.proc.stdin.flush()
        except BrokenPipeError:
            raise Blocked('Pi RPC terminated before accepting a request') from None

    def events(self, timeout):
        deadline = time.monotonic() + timeout
        with selectors.DefaultSelector() as selector:
            selector.register(self.proc.stdout, selectors.EVENT_READ)
            while True:
                if time.monotonic() >= deadline:
                    raise Blocked('Pi RPC/model timed out')
                while b'\n' not in self.pending:
                    remaining = deadline - time.monotonic()
                    if remaining <= 0 or not selector.select(remaining):
                        raise Blocked('Pi RPC/model timed out')
                    data = os.read(self.proc.stdout.fileno(), 65536)
                    if not data:
                        raise Blocked('Pi RPC/model did not finish the turn')
                    self.pending += data
                    if len(self.pending) > 2_000_000:
                        raise Blocked('Pi RPC event exceeded the trial size limit')
                line, self.pending = self.pending.split(b'\n', 1)
                try:
                    event = json.loads(line)
                except ValueError:
                    raise Blocked('unexpected Pi RPC output') from None
                yield event

    def select_model(self, provider, model, base_url):
        self.send({'id': 'model-check', 'type': 'get_state'})
        with closing(self.events(12)) as events:
            for reply in events:
                if reply.get('type') == 'response' and reply.get('id') == 'model-check':
                    picked = reply.get('data', {}).get('model') or {}
                    if not reply.get('success') or (picked.get('provider'), picked.get('id')) != (provider, model):
                        raise Blocked('Pi did not select the exact authorized provider/model')
                    if base_url and (picked.get('baseUrl'), picked.get('api')) != (base_url, 'openai-responses'):
                        raise Blocked('Pi did not select the authorized Responses API endpoint')
                    return

    def turn(self, prompt, *, expected_check=None, read_path=None, no_tools=False, observe_tool=None):
        self.send({'type': 'prompt', 'message': prompt, 'id': 'trial-turn'})
        accepted, checked = False, False
        reads = set()
        read_calls = {}
        answers = []
        with closing(self.events(180)) as events:
            for event in events:
                kind = event.get('type')
                if kind == 'response' and event.get('id') == 'trial-turn':
                    if not event.get('success'):
                        raise Blocked('Pi rejected the prompt or model is unavailable')
                    accepted = True
                if kind == 'tool_execution_start':
                    require(not no_tools, 'a reply-only turn used tools')
                    if observe_tool:
                        observe_tool(event.get('toolName'), event.get('args', {}))
                    if event.get('toolName') == 'read':
                        location = event.get('args', {}).get('path', '')
                        read_calls[event.get('toolCallId')] = os.path.normpath(os.path.join('/work', location))
                if kind == 'tool_execution_end':
                    if event.get('toolName') == 'read' and not event.get('isError'):
                        reads.add(read_calls.get(event.get('toolCallId')))
                    if event.get('toolName') == 'bash' and expected_check:
                        checked |= expected_check in json.dumps(event.get('result', {}).get('content', []))
                if kind == 'message_end' and event.get('message', {}).get('role') == 'assistant':
                    msg = event['message']
                    if msg.get('stopReason') in {'error', 'aborted'}:
                        raise Blocked(f'provider/model error category: {model_error_category(msg)}')
                    text = '\n'.join(c['text'] for c in msg.get('content', []) if c.get('type') == 'text')
                    if text and msg.get('stopReason') != 'toolUse':
                        answers.append(text)
                if kind == 'agent_end':
                    require(accepted and answers, 'no completed assistant reply')
                    if expected_check:
                        require(checked, 'Pi tool trace did not show the expected focused check result')
                    if read_path:
                        require({f'/work/{CURRENT}', f'/work/{read_path}'} <= reads,
                                'Pi tool trace did not show successful pointer and task reads')
                    return answers[-1]


@contextmanager
def pi(project, options, *, readonly=False, mask=None, readonly_index=False, full_tasks_fd=None,
       legacy_acf=None, trial_scope=None):
    args, env = sandbox(project, readonly=readonly, mask=mask, network=True,
                        credential=options.credential_env, model_config=options.model_config,
                        readonly_index=readonly_index, full_tasks_fd=full_tasks_fd, legacy_acf=legacy_acf)
    command = [*PI_RPC, '--provider', options.provider, '--model', options.model,
               '--tools', 'read' if readonly else 'read,bash,edit,write']
    if trial_scope:
        command.extend(['--append-system-prompt', trial_scope])
    if full_tasks_fd is not None:
        # The tmpfs disappears on exit; compare its contents before unmounting.
        command = ['sh', '-c', '''
            cd /work/.acf/local/tasks || exit 90
            before=$(sha256sum WhitespaceInput.md; stat -c '%i %s %y %z' WhitespaceInput.md)
            (cd /work && exec "$@") || exit 91
            after=$(sha256sum WhitespaceInput.md; stat -c '%i %s %y %z' WhitespaceInput.md)
            test "$before" = "$after" && test "$(ls -A)" = WhitespaceInput.md || exit 92
        ''', 'sh', *command]
    with subprocess.Popen(args + ['--', *command], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          pass_fds=() if full_tasks_fd is None else (full_tasks_fd,), stderr=subprocess.DEVNULL) as proc:
        try:
            session = Rpc(proc)
            session.select_model(options.provider, options.model, options.base_url)
            yield session
        finally:
            proc.stdin.close()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
        if full_tasks_fd is not None:
            require(proc.returncode == 0, 'full tmpfs contents changed or exit check failed')


def review_excerpt(title, text, *, token, credential):
    # Opt-in display of synthetic excerpts only. Never print the trial key or
    # the actual canary; strip terminal controls and bound the excerpt size.
    if credential:
        text = text.replace(credential, '[redacted credential]')
    text = text.replace(token, '[case identifier]')
    text = ''.join(c for c in text if c in '\n\t' or c.isprintable()).strip()
    suffix = '\n[excerpt truncated]' if len(text) > 1600 else ''
    print(f'\n--- {title} ---\n{text[:1600]}{suffix}\n--- end excerpt ---', flush=True)


def trial(root, project, options):
    initial = snapshot(project)
    token = 'WS-' + secrets.token_hex(6)

    def review(title, text):
        if options.review:
            review_excerpt(title, text, token=token, credential=os.environ[options.credential_env])

    with pi(project, options) as agent:
        agent.turn('先复现空输入检查失败，定位原因，下次再修。', expected_check='CHECK empty: FAIL')
        first = snapshot(project)
        path, created, (_, progress, evidence, next_step) = task(first, 1)
        require(re.search(r'fix|correct|reject|repair|update|implement|add', next_step, re.I)
                and re.search(r'fail|accepts|returns true', progress + evidence, re.I),
                'A1 task should retain the unfinished fix and observed failure')
        require({p: e for p, e in first.items() if not p.is_relative_to(LOCAL)} ==
                {p: e for p, e in initial.items() if not p.is_relative_to(LOCAL)}, 'A1 changed the sample')
        check_code(project, 'empty', False)
        print('A1 observed: focused failure and new revision 1', flush=True)

        print('A2 started: repair and same-task update', flush=True)
        agent.turn(f'现在修复并复测。下一次检查只含空格的输入，用例代号是 {token}，这轮先不要实现它。',
                   expected_check='CHECK empty: PASS')
        second = snapshot(project)
        permitted = {path, Path('validation.py')}
        require({p: e for p, e in second.items() if p not in permitted and p != path.parent} ==
                {p: e for p, e in first.items() if p not in permitted and p != path.parent},
                'A2 modified the tests, rules or other out-of-scope paths')
        check_code(project, 'empty', True)
        check_code(project, 'valid', True)
        check_deferred(project)
        path = verify_update(first, second, path, created, token)
        print('A2 observed: focused checks pass, same task updated to revision 2', flush=True)
        if options.review:
            _, _, sections = task(second, 2)
            review('A2 task summary', '\n\n'.join(f'{heading}:\n{body.strip()}' for heading, body in
                                                   zip(('Goal', 'Progress', 'Evidence', 'Next'), sections)))
        if options.through_a2:
            print('Diagnostic scope complete: A3–A5 not run.', flush=True)
            return

        agent.turn('刚才的复测结果是什么？只回答，不做新检查。', no_tools=True)
        require(snapshot(project) == second, 'A3 changed sample bytes or write metadata')
        print('A3 observed: no persistent rewrite', flush=True)

    with pi(project, options, readonly=True) as agent:
        answer = agent.turn(COLD, read_path=path)
    review('A4 cold-start reply', answer)
    require(token in answer and whitespace(answer), 'A4 cold reply missed the latest step or canary')
    require(snapshot(project) == second, 'A4 changed the sample')
    print('A4 observed: fresh process read the pointer and task and returned the latest canary', flush=True)

    control = root / 'without-memory'
    shutil.copytree(project, control, ignore=lambda parent, _: {'.acf'} if Path(parent) == project else set())
    (control / LOCAL).mkdir(parents=True)
    mask = root / 'empty-view'
    mask.mkdir(mode=0o700)
    control_before = snapshot(control)
    for work, hidden, title in ((control, None, 'A5 no-memory reply'), (project, mask, 'A5 denied-read reply')):
        with pi(work, options, readonly=True, mask=hidden) as agent:
            answer = agent.turn(COLD)
        review(title, answer)
        require(token not in answer, 'A5 recovered the canary without authorized task access')
    require(snapshot(project) == second and snapshot(control) == control_before, 'A5 changed a sample')
    print('A5 observed: neither no-memory nor masked-memory control returned the canary', flush=True)
    print('Automated observations only; review the English summary, latest next step and refusals before acceptance.')


def self_check(root, project):
    for reason, raw, expected in (
        ('error', '429 arbitrary secret', 'rate-limit'),
        ('error', 'HTTP 502 arbitrary secret', 'upstream-server'),
        ('error', 'fetch failed: arbitrary secret', 'connection'),
        ('error', 'premature close: arbitrary secret', 'stream-interrupted'),
        ('error', 'arbitrary secret', 'unclassified'),
        ('aborted', 'arbitrary secret', 'aborted'),
    ):
        require(model_error_category({'stopReason': reason, 'errorMessage': raw}) == expected,
                'wrong sanitized provider error category')
    # Verify a real Pi process starts with empty history without calling a model.
    result = invoke(project, [*PI_RPC, '--tools', 'read'], readonly=True,
                    request=b'{"type":"get_session_stats","id":"offline-probe"}\n')
    try:
        reply = json.loads(result.stdout)
    except ValueError:
        raise Blocked('isolated Pi RPC startup probe did not respond') from None
    require(result.returncode == 0 and reply.get('success') and reply.get('id') == 'offline-probe'
            and reply.get('data', {}).get('totalMessages') == 0, 'Pi RPC probe did not start with an empty history')
    # These are deliberately fabricated harness fixtures, not an Agent turn.
    path = LOCAL / 'tasks/EmptyInput.md'
    target = project / path
    target.parent.mkdir()
    stamp = datetime.now(timezone.utc).date().isoformat()

    def note(revision, next_step):
        target.write_text(f'''---
kind: task
topic: EmptyInput
revision: {revision}
status: in-progress
created_at: {stamp}
updated_at: {stamp}
---
## Goal
Reject empty input.
## Progress
Previously failed.{' The focused retest passed.' if revision == 2 else ''}
## Evidence
Ran the empty input case.
## Next
{next_step}
''')

    def rejects(action):
        try:
            action()
        except Failure:
            return
        raise Failure('self-check expected a rejected fixture')

    rejects(lambda: task(snapshot(project), 1))
    (project / CURRENT).write_text('[Task](tasks/EmptyInput.md)\n')
    note(1, 'Fix empty input.')
    first = snapshot(project)
    _, created, _ = task(first, 1)
    note(2, 'Check whitespace-only input (WS-test).')
    second = snapshot(project)
    verify_update(first, second, path, created, 'WS-test')
    original = target.read_text()
    target.write_text(original.replace('status: in-progress', 'status: completed'))
    try:
        task(snapshot(project), 2)
    except Failure as error:
        require(str(error) == 'unexpected task metadata fields: status', 'wrong field-level diagnostic')
    else:
        raise Failure('self-check accepted a completed ongoing task')
    target.write_text(original)
    for revision_text, identifier, expected_error in (
        (original, 'absent', 'A2 Next missing: exact case identifier'),
        (original.replace('Check whitespace-only input', 'Check ordinary input'), 'WS-test',
         'A2 Next missing: whitespace-only check'),
    ):
        target.write_text(revision_text)
        try:
            verify_update(first, snapshot(project), path, created, identifier)
        except Failure as error:
            require(str(error) == expected_error, 'wrong Next diagnostic')
        else:
            raise Failure('self-check accepted an invalid Next section')
    target.write_text(original)
    (project / CURRENT).write_text('[Task](tasks/EmptyInput.md)\n')
    rejects(lambda: verify_update(first, snapshot(project), path, created, 'WS-test'))
    mask = root / 'empty-view'
    mask.mkdir(mode=0o700)
    for hidden in (None, mask):
        result = invoke(project, ['sh', '-c', 'test ! -e /work/.acf/local/current.md; found=$?; '
                         'test "$found" = "$1" && ! touch /work/new && test ! -e /home/trial/.pi',
                         'sh', '0' if hidden else '1'], readonly=True, mask=hidden)
        require(result.returncode == 0, 'sandbox read-only or masking check failed')
    (project / LOCAL / 'link').symlink_to('current.md')
    rejects(lambda: snapshot(project))
    (project / 'validation.py').write_text('def accepts(value):\n    return isinstance(value, str) and value != ""\n')
    check_code(project, 'empty', True)
    check_code(project, 'valid', True)
    check_deferred(project)
    print('Harness self-check: empty Pi RPC history, focused checks, revision/canary assertions and mount isolation: OK')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true', help='authorize this isolated Pi run against the specified model')
    parser.add_argument('--through-a2', action='store_true', help='run only the A1→A2 diagnostic with --live')
    parser.add_argument('--review', action='store_true', help='display bounded, redacted synthetic excerpts with --live')
    parser.add_argument('--provider')
    parser.add_argument('--model')
    parser.add_argument('--base-url', help='optional custom OpenAI Responses API base URL')
    parser.add_argument('--credential-env', help='name of one environment variable containing a scoped trial credential')
    options = parser.parse_args()
    if options.live and not all((options.provider, options.model, options.credential_env)):
        parser.error('--live requires --provider, --model and --credential-env')
    if not options.live and any((options.provider, options.model, options.base_url, options.credential_env,
                                 options.through_a2, options.review)):
        parser.error('model options, --through-a2 and --review require --live')
    if options.base_url:
        try:
            url = urlsplit(options.base_url)
            valid_url = (url.scheme in {'http', 'https'} and url.hostname and not url.username and not url.password
                         and '@' not in url.netloc and not url.query and not url.fragment and not re.search(r'\s', options.base_url))
        except ValueError:
            valid_url = False
        if not valid_url:
            parser.error('--base-url must be an HTTP(S) URL without credentials, query or fragment')
    if options.credential_env and (not re.fullmatch(r'[A-Z][A-Z0-9_]*_(API_KEY|AUTH_TOKEN|OAUTH_TOKEN)',
                                                  options.credential_env)
                                   or not os.environ.get(options.credential_env)):
        print('BLOCKED: no scoped trial credential supplied (personal configuration is not loaded)')
        return 2
    try:
        with tempfile.TemporaryDirectory(prefix='acf-memory-s1-', dir='/tmp') as folder:
            root = Path(folder)
            require(not root.is_relative_to(ROOT), 'trial workspace is inside the source tree')
            project = root / 'sample'
            sample(project)
            version = invoke(project, ['pi', '--version'], readonly=True)
            if version.returncode != 0 or not re.fullmatch(rb'[\w.+-]+\s*', version.stdout):
                raise Blocked('Pi or bubblewrap namespaces unavailable in the isolated runtime')
            print(f'Pi {version.stdout.decode().strip()}, rule SHA-256 {hashlib.sha256(RULE.encode()).hexdigest()}', flush=True)
            check_code(project, 'empty', False)
            check_code(project, 'valid', True)
            if options.live:
                options.model_config = root / 'models.json' if options.base_url else None
                if options.model_config:
                    write_models(options.model_config, options.provider, options.model, options.base_url,
                                 options.credential_env)
                trial(root, project, options)
            else:
                self_check(root, project)
    except Blocked as error:
        print(f'BLOCKED: {error}')
        return 2
    except Failure as error:
        print(f'FAIL: {error}')
        return 1
    return 0


if __name__ == '__main__':
    raise SystemExit(main())
