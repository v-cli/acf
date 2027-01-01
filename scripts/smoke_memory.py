"""Check an ACF candidate's global discovery and isolated repository memory."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile


class MemorySmoke:
    def __init__(self, work):
        self.project = work / 'memory project'
        self.outside = work / 'outside'
        self.data = work / 'memory data'
        self.cache = work / 'memory cache'
        self.home = work / 'memory home'
        for folder in (self.project, self.outside, self.home):
            folder.mkdir()
        (self.project / 'README.md').write_text('Test fixture.\n', encoding='utf-8')
        self.env = dict(os.environ, ACF_DATA_HOME=str(self.data), ACF_CACHE_HOME=str(self.cache),
                        HOME=str(self.home), USERPROFILE=str(self.home), PATH=str(work / 'no-bin'))
        self.term = 'AcfSmokeTimezone'

    def call(self, tool, *args, outside=False):
        p = subprocess.run([str(tool), '--json', *args], env=self.env,
                           cwd=self.outside if outside else self.project,
                           capture_output=True, encoding='utf-8', timeout=60)
        assert p.returncode == 0 and not p.stderr, (args, p.returncode, p.stdout, p.stderr)
        out = json.loads(p.stdout)
        assert out['ok'], out
        return out['data']

    def apply(self, tool, *args):
        token = self.call(tool, *args)['preview_token']
        result = self.call(tool, *args, '--apply', token, '--yes')
        assert result['applied'], result
        return result

    def discover(self, tool):
        cap = self.call(tool, 'capabilities', outside=True)
        assert cap['networkByDefault'] is False, cap
        assert 'project' in cap['memorySearchScopes'], cap
        skill = self.call(tool, 'resource', 'skill/human-efficient-development', outside=True)
        assert '# Human-efficient development' in skill['content'], skill
        for label, root in (('HOME', self.home), ('outside directory', self.outside)):
            entries = sorted(entry.name for entry in root.iterdir())
            assert not entries, f'Read-only discovery left entries in {label}: {entries!r}'

    def attach(self, tool, *paths):
        self.apply(tool, 'node', 'attach', '--source', 'README.md', *paths)

    def search(self, tool):
        return self.call(tool, 'memory', 'search', self.term, '--scope', 'project')['items']

    def seed(self, tool):
        self.discover(tool)
        assert not self.data.exists() and not self.cache.exists()
        self.apply(tool, 'node', 'init')
        self.attach(tool)
        share = ('memory', 'share-new', '--kind', 'decision', '--title', 'Smoke timezone',
                 '--keywords', 'SmokeTimezone', '--body', f'Use UTC for {self.term}.', '--language', 'en')
        self.note = self.apply(tool, *share)['search']['source']
        assert (self.project / self.note).is_file()
        assert self.search(tool) == []
        self.attach(tool, '--source', self.note)
        self.task = self.call(tool, 'task', 'checkpoint', '--goal', 'check smoke fixture',
                              '--source', 'README.md', '--yes')['task_id']
        assert (self.data / 'registry.sqlite').is_file()
        self.before = self.snapshot()
        self.check(tool)

    def snapshot(self):
        return {p: p.read_bytes() if p.is_file() else None
                for root in (self.project, self.data) for p in root.rglob('*')}

    def check(self, tool):
        self.discover(tool)
        hits = self.search(tool)
        assert [(x['path'], x['status']) for x in hits] == [(self.note, 'candidate')], hits
        assert self.call(tool, 'memory', 'search', self.term)['items'] == []
        selection = self.call(tool, 'context', 'build', '--goal', 'Test the fixture',
                              '--project-memory', self.term)['capability_selection']
        assert selection['builtin_skill']['state'] == 'automatic', selection
        assert selection['project_memory']['items'] == hits, selection
        result = self.call(tool, 'task', 'resolve')
        assert result['state'] == 'available' and result['record']['task_id'] == self.task, result
        assert self.snapshot() == self.before, 'Project or private data changed'
        assert not self.cache.exists()

    def revoke(self, tool):
        self.attach(tool)
        assert self.search(tool) == []
        path = self.project / self.note
        assert path.read_bytes() == self.before[path], 'Revocation altered the shared note'


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('acf', type=Path)
    args = parser.parse_args()
    tool = args.acf.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix='acf memory ') as tmp:
        fixture = MemorySmoke(Path(tmp).resolve())
        fixture.seed(tool)
        fixture.revoke(tool)
    print('Verified global discovery, authorized project memory, private task readback and revocation')
