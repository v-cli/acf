"""Derive a second native build in a disposable main-branch rehearsal checkout. Never for tags."""
import argparse
import os
from pathlib import Path
import re
import release


def next_version(base):
    v = base.split('+')[0]
    if '-' in v:
        return v + '.pilot.2'
    major, minor, patch = v.split('.')
    return f'{major}.{minor}.{int(patch) + 1}'


def configure():
    if (os.environ.get('GITHUB_EVENT_NAME'), os.environ.get('GITHUB_REF')) != ('workflow_dispatch', 'refs/heads/main'):
        raise SystemExit('next build is permitted only for a main rehearsal')
    old = release.version()
    new = next_version(old)
    cargo, lock = Path('Cargo.toml'), Path('Cargo.lock')
    text = cargo.read_text()
    if text.count(f'version = "{old}"') != 3:
        raise SystemExit('unexpected workspace version layout')
    data, count = re.subn(r'(\[\[package\]\]\nname = "(?:acf|acf-core|acf-runtime)"\nversion = ")' + re.escape(old) + '"',
                          lambda m: m[1] + new + '"', lock.read_text())
    if count != 3:
        raise SystemExit('unexpected workspace lock layout')
    cargo.write_text(text.replace(f'version = "{old}"', f'version = "{new}"'))
    lock.write_text(data)
    if release.version() != new:
        raise SystemExit('pilot version mismatch')
    print(new)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--print-for', help='print only the derived version for this base')
    args = parser.parse_args()
    if args.print_for:
        print(next_version(args.print_for))
    else:
        configure()
