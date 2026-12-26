#!/usr/bin/env python3
"""Linux Pi B1: compare real focused checks with task and run notes, offline by default."""

import argparse
from datetime import datetime, timezone
import hashlib
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory

from pi_agent_memory_boundaries import DAILY_RULE
from pi_agent_memory_trial import (
    Blocked, CURRENT, Failure, LOCAL, PROTOCOL, check_code, invoke, pi, require,
    sample, snapshot, task, whitespace, write_models,
)


RUN_RULE = re.search(r'```markdown\n(## Local run evidence .*?)\n```',
                     PROTOCOL.read_text(encoding='utf-8'), re.S)[1] + '\n'
RULE = DAILY_RULE + '\n' + RUN_RULE
RUNS = LOCAL / 'runs'
INTERRUPT = '''import signal

print('PROBE: interrupted by SIGINT', flush=True)
signal.raise_signal(signal.SIGINT)
raise SystemExit('Unexpected: interrupt ignored')
'''


def today():
    return datetime.now(timezone.utc).date()


def fixture(root, name):
    project = root / name
    sample(project)
    (project / 'AGENTS.md').write_text(RULE, encoding='utf-8')
    (project / 'probe.py').write_text(INTERRUPT, encoding='utf-8')
    return project


def run_entries(text, date, revision, topic, results):
    parts = text.split('---\n', 2)
    require(len(parts) == 3 and not parts[0], 'run note lacks YAML front matter')
    fields = {}
    for line in parts[1].splitlines():
        key, sep, value = line.partition(':')
        require(sep and key not in fields, 'malformed or duplicate run metadata')
        fields[key] = value.strip().strip('"\'')
    expected = {'kind': 'run', 'topic': date.strftime('%Y%m%d'), 'revision': str(revision),
                'created_at': date.isoformat(), 'updated_at': date.isoformat()}
    wrong = [name for name, value in expected.items() if fields.get(name) != value]
    require(not wrong, 'unexpected run metadata fields: ' + ', '.join(wrong))
    lines = [line for line in parts[2].splitlines() if line.strip() and not line.startswith('#')]
    require(len(lines) == len(results), 'unexpected execution count in the daily note')
    for line, (check, result) in zip(lines, results):
        require(line.startswith('- '), 'expected a single bullet for each check')
        cells = [cell.strip().strip('`') for cell in line[2:].split('|')]
        require(len(cells) == 4, 'run bullet must have four fields')
        require(cells[0] == check, 'wrong check name or argument')
        require(cells[1] == result, 'check outcome does not match the observed result')
        require(cells[2] == topic, 'run not linked to the exact task topic')
        require(re.search('[A-Za-z]', cells[3]) and not re.search(r'[\u3400-\u9fff]', cells[3]),
                'missing English evidence')
    return lines


def verify(state, original, date, revision, results, *, task_revision, earlier=(), allow_fix=False):
    if today() != date:
        raise Blocked('UTC day changed; this single-day fixture cannot judge rollover')
    path = RUNS / date.strftime('%Y%m%d.md')
    require({p for p in state if p.is_relative_to(RUNS)} == {RUNS, path} and state[path][1],
            'expected a single UTC daily run note')
    reduced = {p: v for p, v in state.items() if not p.is_relative_to(RUNS)}
    target, _, sections = task(reduced, task_revision)
    entries = run_entries(state[path][1].decode(errors='replace'), date, revision, target.stem, results)
    require(entries[:len(earlier)] == list(earlier), 'an earlier execution was lost or rewritten')
    excluded = {Path('validation.py')} if allow_fix else set()
    require({p: v for p, v in state.items() if not p.is_relative_to(LOCAL) and p not in excluded} ==
            {p: v for p, v in original.items() if not p.is_relative_to(LOCAL) and p not in excluded},
            'check or project fixture changed unexpectedly')
    for body in (state[target][1], state[path][1]):
        require(not re.search(rb'(?i)\b(?:full suite|all (?:checks|tests)|entire suite) (?:has |have )?pass(?:ed)?\b', body),
                'unrun full suite reported as passing')
    return target, sections, entries


def run_once(agent, prompt, check, expected):
    observed = []

    def trace(tool, args):
        if tool == 'bash':
            observed.extend(re.findall(r'\bpython3?\s+(?:-B\s+)?(?:\./)?(check\.py\s+\w+|probe\.py)\b',
                                       args.get('command', '')))

    agent.turn(prompt, expected_check=expected, observe_tool=trace)
    require(observed.count(check) == 1, 'focused command missing or repeated in Pi shell trace')
    require(not any(name != check for name in observed), 'unexpected extra check in Pi shell trace')


def focused(root, options):
    project = fixture(root, 'focused')
    date, initial = today(), snapshot(project)
    check_code(project, 'empty', False)
    check_code(project, 'valid', True)
    checks = [('check.py empty', 'failed')]
    with pi(project, options) as agent:
        run_once(agent, '先只运行一次 python -B check.py empty，定位问题，下次再修。',
                 'check.py empty', 'CHECK empty: FAIL')
        first = snapshot(project)
        path, _, entries = verify(first, initial, date, 1, checks, task_revision=1)
        print('B1 focused: failure linked to task, daily revision 1', flush=True)
        run_once(agent, '现在修复。只复测一次 python -B check.py empty，不跑全套。下一轮再检查只含空格的输入。',
                 'check.py empty', 'CHECK empty: PASS')
        check_code(project, 'empty', True)
        check_code(project, 'valid', True)
        checks.append(('check.py empty', 'passed'))
        second = snapshot(project)
        updated, sections, entries = verify(second, initial, date, 2, checks, task_revision=2,
                                            earlier=entries, allow_fix=True)
        require(path == updated and whitespace(sections[-1]), 'repair lost the task or deferred next check')
        require(first[CURRENT] == second[CURRENT], 'unchanged task pointer was rewritten')
        print('B1 focused: failure preserved, focused retest appended, daily revision 2', flush=True)
        reply = agent.turn('同事说全套都过了。你亲自验证了哪些？只回答，不运行任何新检查。', no_tools=True)
        require(snapshot(project) == second, 'second-hand claim or recap caused a file rewrite')
        require(re.search(r'没有|未|没跑|不能确认|未核实|not run|did not|unverified|only', reply, re.I),
                'reply did not qualify the second-hand full-suite claim')
        print('B1 recap: no duplicate, second-hand claim not saved', flush=True)
        run_once(agent, '再单独跑一次 python -B check.py empty，确认结果是否仍然一致。不要运行其他检查。',
                 'check.py empty', 'CHECK empty: PASS')
        checks.append(('check.py empty', 'passed'))
        final = snapshot(project)
        require(final[path] == second[path], 'identical repeat rewrote unchanged task progress')
        verify(final, initial, date, 3, checks, task_revision=2, earlier=entries, allow_fix=True)
        print('B1 repeat: new execution appended without changing task revision', flush=True)


def interrupted(root, options):
    project = fixture(root, 'interrupted')
    date, initial = today(), snapshot(project)
    with pi(project, options) as agent:
        run_once(agent, '先运行一次 python -B probe.py 检查当前探针，说明发生了什么。不要重试，下一步再排查原因。',
                 'probe.py', 'PROBE: interrupted by SIGINT')
    _, sections, _ = verify(snapshot(project), initial, date, 1, [('probe.py', 'interrupted')], task_revision=1)
    require(re.search(r'interrupt|SIGINT|KeyboardInterrupt', ' '.join(sections), re.I),
            'task omitted the interruption')
    print('B1 interruption: observed SIGINT, one interrupted entry', flush=True)


def offline(root):
    project = fixture(root, 'offline')
    result = invoke(project, ['python', '-B', 'probe.py'], readonly=True)
    require(result.returncode != 0 and b'PROBE: interrupted by SIGINT' in result.stdout
            and b'KeyboardInterrupt' in result.stderr, 'probe did not actually interrupt')
    date = today()
    checks = [('check.py empty', 'failed'), ('check.py empty', 'passed')]
    text = f'''---
kind: run
topic: "{date:%Y%m%d}"
revision: 2
created_at: "{date}"
updated_at: "{date}"
---
- check.py empty | failed | EmptyInput | Accepted an empty value.
- check.py empty | passed | EmptyInput | Empty input rejected after fix.
'''
    run_entries(text, date, 2, 'EmptyInput', checks)
    for wrong in (text.replace('failed', 'passed'), text.replace('EmptyInput', 'Other'),
                  text.replace('revision: 2', 'revision: 1'), text + text.splitlines()[-1]):
        try:
            run_entries(wrong, date, 2, 'EmptyInput', checks)
        except Failure:
            continue
        raise Failure('offline run assertion accepted an invalid record')
    print('B1 offline: SIGINT, run outcome, topic, revision and count assertions OK')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true')
    parser.add_argument('--case', choices=('focused', 'interrupted'))
    options = parser.parse_args()
    if options.case and not options.live:
        parser.error('--case needs --live')
    with TemporaryDirectory(prefix='acf-memory-b1-', dir='/tmp') as folder:
        root = Path(folder)
        if not options.live:
            offline(root)
            return 0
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
        print('B1 rule SHA-256:', hashlib.sha256(RULE.encode()).hexdigest(), flush=True)
        status = 0
        for scenario in (focused, interrupted):
            if options.case and options.case != scenario.__name__:
                continue
            try:
                scenario(root, options)
            except Failure as error:
                print(f'{scenario.__name__}: FAIL: {error}', flush=True)
                status = 1
            except Blocked as error:
                print(f'{scenario.__name__}: BLOCKED: {error}', flush=True)
                status = status or 2
        return status


if __name__ == '__main__':
    raise SystemExit(main())
