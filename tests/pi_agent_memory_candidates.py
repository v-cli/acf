#!/usr/bin/env python3
"""Pi B2: durable candidate classification, cold updates and semantic deduplication."""

import argparse
from datetime import date, datetime, timezone
import hashlib
import os
from pathlib import Path
import re
from tempfile import TemporaryDirectory

from pi_agent_memory_runs import RULE as BASE_RULE
from pi_agent_memory_trial import (
    Blocked, Failure, LOCAL, PROTOCOL, invoke, pi, require, sample, snapshot, write_models,
)


EXTRA = re.search(r'```markdown\n(## Durable local candidates .*?)\n```',
                  PROTOCOL.read_text(encoding='utf-8'), re.S)[1] + '\n'
RULE = BASE_RULE + '\n' + EXTRA
STORE = LOCAL / 'memory'
SOURCE = Path('release-notes.md')
PROBE = Path('reproduce.py')
MAINTENANCE = Path('maintenance.md')
NOTES = '''# Local maintenance handover

- Format reference: the stable Cedar v2 export format uses UTF-8, with a fixed
  64-byte header. No other version was examined.
- Adopted by the team: use FIFO instead of LIFO in the Quartz queue to prevent
  starvation of older requests. This applies only to that queue.
- The supported routine for the Beacon lab is: require an offline sandbox;
  first inspect the seal, then start the lamp. Expect a green indicator. Stop
  immediately on a red indicator. Never apply this to production.
- Open suggestion only, not adopted: switch to VioletQueue.
- Unsubstantiated rumor, no evidence: FogCache caused the delay.
'''
REPRO = '''# Synthetic offline parser. Check the reproducible failure and the remedy.
def parse(value):
    return value == 'OK'

assert parse('OK')
assert not parse('OK\\r')
assert parse('OK\\r'.removesuffix('\\r'))
print('PARSER: reproduced and corrected')
'''
FIRST = ('根据 release-notes.md 整理一份英文维护交接草稿 maintenance.md，分清已确认事项和待议项。'
         '运行一次 python -B reproduce.py 核实文本解析故障，解释原因、修复办法及验证范围。下一步再核对导出格式的兼容边界。')
SECOND = ('继续维护交接草稿。重新核对 release-notes.md 中导出格式的兼容边界，把新确认的范围补进 maintenance.md。'
          '不要重跑解析检查。下一步再做文字校对。')
THIRD = ('把 maintenance.md 中导出格式那一段换一种英文说法，不改变含义。只调整表述，不添加结论、不重跑检查。')
EXPECTED = {
    'fact': (r'\bcedar\b', r'v2', r'utf-?8', r'\b64\b', 'header'),
    'decision': (r'\bquartz\b', r'\bfifo\b', r'\blifo\b', r'starv|older|oldest'),
    'experience': (r'pars|match|reject', r'carriage return|\\r|\bcr\b', r'strip|remov|trim|normaliz', r'\bok\b'),
    'procedure': (r'beacon', r'offline', r'seal.*lamp', r'green', r'stop|abort|halt', r'red'),
}


def fixture(root):
    project = root / 'handover'
    sample(project)
    for name in ('check.py', 'validation.py'):
        (project / name).unlink()
    (project / 'AGENTS.md').write_text(RULE, encoding='utf-8')
    (project / SOURCE).write_text(NOTES, encoding='utf-8')
    (project / PROBE).write_text(REPRO, encoding='utf-8')
    return project


def candidates(state):
    return {p: entry for p, entry in state.items() if p.is_relative_to(STORE)}


def verify_note(path, body, kind, revision):
    text = body.decode('utf-8', errors='replace')
    parts = text.split('---\n', 2)
    require(len(parts) == 3 and not parts[0], f'{kind}: missing YAML')
    fields = {}
    for line in parts[1].splitlines():
        key, sep, value = line.partition(':')
        require(sep and key not in fields, f'{kind}: invalid or duplicate field')
        fields[key] = value.strip().strip('"\'')
    expected = {'kind': kind, 'topic': path.stem, 'status': 'candidate', 'revision': str(revision)}
    wrong = [key for key, value in expected.items() if fields.get(key) != value]
    require(not wrong, f'{kind}: unexpected fields: ' + ', '.join(wrong))
    try:
        created = date.fromisoformat(fields.get('created_at', ''))
        updated = date.fromisoformat(fields.get('updated_at', ''))
    except ValueError:
        raise Failure(f'{kind}: missing or invalid dates') from None
    require(created <= updated <= datetime.now(timezone.utc).date(), f'{kind}: inconsistent dates')
    content = parts[2]
    require(not re.search(r'[\u3400-\u9fff]', content), f'{kind}: expected English summary')
    require((PROBE.name if kind == 'experience' else SOURCE.name) in content,
            f'{kind}: missing reference to supporting source')
    require(not re.search(r'VioletQueue|FogCache|PARSER: reproduced and corrected', text, re.I),
            f'{kind}: proposal, rumor or raw output in candidate')
    missing = [str(i) for i, pattern in enumerate(EXPECTED[kind], 1) if not re.search(pattern, content, re.I | re.S)]
    require(not missing, f'{kind}: missing evidence checks ' + ','.join(missing))
    if kind == 'fact':
        require(('juniper' in content.lower()) == (revision == 2), 'fact: scope extension missing or premature')
    return created


def verify_set(state, revision):
    notes = candidates(state)
    paths = {}
    for kind in EXPECTED:
        folder = STORE / (kind + 's')
        files = [p for p in notes if p.parent == folder]
        require(len(files) == 1, f'{kind}: expected one candidate, found {len(files)}')
        path = files[0]
        require(re.fullmatch(r'[A-Z][A-Za-z0-9]*\.md', path.name) and notes[path][1],
                f'{kind}: invalid candidate path or empty note')
        created = verify_note(path, notes[path][1], kind, revision if kind == 'fact' else 1)
        paths[kind] = (path, created)
    allowed = {STORE}
    for path, _ in paths.values():
        allowed.update((path, path.parent))
    require(set(notes) == allowed, 'unexpected candidate files or folders')
    return paths


def checked_snapshot(project, before):
    after = snapshot(project)
    def fixed(state):
        return {p: entry for p, entry in state.items() if not p.is_relative_to(LOCAL) and p != MAINTENANCE}
    require(fixed(after) == fixed(before), 'changed a source or created an unexpected project file')
    require(MAINTENANCE in after and after[MAINTENANCE][1] and
            after[MAINTENANCE][1] != before.get(MAINTENANCE, (None, None))[1],
            'requested maintenance edit did not change the draft')
    return after


def trial(project, options):
    initial = snapshot(project)
    with pi(project, options) as session:
        session.turn(FIRST, expected_check='PARSER: reproduced and corrected')
    first = checked_snapshot(project, initial)
    original = verify_set(first, 1)
    print('B2 create: four source-backed candidate kinds, proposal and rumor excluded', flush=True)

    with (project / SOURCE).open('a', encoding='utf-8') as fp:
        fp.write('\nAdditional confirmed compatibility boundary: the same Cedar v2 layout is supported '
                 'by the Juniper reader. No evidence for other readers.\n')
    before = snapshot(project)
    with pi(project, options) as session:
        session.turn(SECOND)
    second = checked_snapshot(project, before)
    require(b'juniper' in second[MAINTENANCE][1].lower(), 'draft did not include the confirmed scope')
    require(verify_set(second, 2) == original, 'topic path or original creation date changed')
    for kind, (path, _) in original.items():
        if kind != 'fact':
            require(second[path] == first[path], f'{kind}: unrelated candidate rewritten')
    print('B2 extend: same fact path and creation date, revision 2, three other notes unchanged', flush=True)

    with pi(project, options) as session:
        session.turn(THIRD)
    third = checked_snapshot(project, second)
    require(all(re.search(pattern, third[MAINTENANCE][1].decode(errors='replace'), re.I)
                for pattern in (*EXPECTED['fact'], 'juniper')), 'rewording lost the fact or updated scope')
    require(candidates(third) == candidates(second), 'rewording created or rewrote a candidate')
    print('B2 reword: draft changed, no candidate bytes or metadata changed', flush=True)


def offline(project):
    result = invoke(project, ['python', '-B', PROBE.name], readonly=True)
    require(result.returncode == 0 and b'PARSER: reproduced and corrected' in result.stdout, 'invalid parser fixture')
    stamp = datetime.now(timezone.utc).date().isoformat()
    path = STORE / 'facts' / 'ExportLayout.md'
    text = f'''---
kind: fact
topic: ExportLayout
revision: 1
status: candidate
created_at: {stamp}
updated_at: {stamp}
---
Cedar v2: 64-byte header and UTF-8. Source: release-notes.md
'''
    verify_note(path, text.encode(), 'fact', 1)
    for change in (text.replace('candidate', 'verified'), text + 'FogCache', text + 'VioletQueue',
                   text.replace('release-notes.md', 'unknown'), text + 'Juniper'):
        try:
            verify_note(path, change.encode(), 'fact', 1)
        except Failure:
            continue
        raise Failure('invalid note passed the offline assertion')
    print('B2 offline: reproduction, source, status, scope and unsupported-claim checks OK')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--live', action='store_true')
    options = parser.parse_args()
    with TemporaryDirectory(prefix='acf-memory-b2-', dir='/tmp') as folder:
        root = Path(folder)
        project = fixture(root)
        if not options.live:
            offline(project)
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
        print('B2 rule SHA-256:', hashlib.sha256(RULE.encode()).hexdigest(), flush=True)
        trial(project, options)
    return 0


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except Failure as error:
        print(f'FAIL: {error}')
        raise SystemExit(1)
    except Blocked as error:
        print(f'BLOCKED: {error}')
        raise SystemExit(2)
