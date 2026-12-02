"""Embedded in a trusted acf binary, alongside the existing ACF manifest verifier.
The install root and its parent must be private, local directories, never a shared/project tree.
"""
import argparse
from contextlib import contextmanager, nullcontext
import gzip
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile

LIMIT = 96 * 1024 * 1024


def need(ok, message):
    if not ok:
        raise ValueError(message)


def precedence(v):
    n = r'(0|[1-9][0-9]*)'
    ids = r'[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*'
    m = re.fullmatch(rf'{n}\.{n}\.{n}(?:-({ids}))?(?:\+{ids})?', v)
    need(m and len(v) <= 128, 'invalid SemVer')
    pre = m[4].split('.') if m[4] else []
    need(all(not (s.isdigit() and len(s) > 1 and s[0] == '0') for s in pre), 'invalid prerelease')
    return (*map(int, m.groups()[:3]), not pre, tuple((0, int(s)) if s.isdigit() else (1, s) for s in pre))


def host():
    need(platform.machine().lower() in ('x86_64', 'amd64'), 'expected x64 host')
    if os.name == 'nt':
        return 'x86_64-pc-windows-msvc'
    need(sys.platform == 'linux' and platform.libc_ver()[0] == 'glibc', 'expected GNU/Linux or Windows')
    return 'x86_64-unknown-linux-gnu'


def names(target):
    win = target.endswith('msvc')
    suffix = '.exe' if win else ''
    return ('acf' + suffix, 'acf-launcher' + suffix, 'README.md', 'LICENSE', 'install.ps1' if win else 'install.sh')


def physical(p):
    # Rust's current_exe() can return a Windows extended drive path. Do not accept UNC paths.
    if os.name == 'nt' and re.match(r'^\\\\\?\\[A-Za-z]:\\', str(p)):
        p = Path(str(p)[4:])
    need(p.is_absolute() and p == p.resolve(), 'expected an absolute physical path')
    if os.name == 'nt':
        import ctypes
        need(re.fullmatch(r'[a-zA-Z]:', p.drive) and ctypes.windll.kernel32.GetDriveTypeW(p.anchor) == 3,
             'expected a local fixed drive')
    return p


def plain(p, directory=False):
    s = p.lstat()
    need(not getattr(s, 'st_file_attributes', 0) & 0x400 and
         (stat.S_ISDIR if directory else stat.S_ISREG)(s.st_mode), 'unexpected link or file type: ' + p.name)
    return p


def small(p, limit=65536):
    with plain(p).open('rb') as f:
        data = f.read(limit + 1)
    need(len(data) <= limit, 'oversized metadata')
    return data


def copy_bounded(source, dest, limit):
    total = 0
    with dest.open('xb') as out:
        while True:
            chunk = source.read(min(limit - total + 1, 1024 * 1024))
            if not chunk:
                return total
            total += len(chunk)
            need(total <= limit, 'size limit exceeded')
            out.write(chunk)


def digest(p):
    h = hashlib.sha256()
    with plain(p).open('rb') as f:
        for block in iter(lambda: f.read(1024 * 1024), b''):
            h.update(block)
    return h.hexdigest()


def checked_snapshot(a, tmp, target, verifier):
    need(re.fullmatch('[a-f0-9]{40}', a.commit), 'expected full commit SHA')
    src = plain(a.bundle.resolve(), True)
    for name, limit in [('release.json', 65536), ('release.json.sigstore.json', 1024 * 1024)]:
        (tmp / name).write_bytes(small(src / name, limit))
    ext = '.zip' if target.endswith('msvc') else '.tar.gz'
    archive = tmp / f'acf-{a.version}-{target}{ext}'
    with plain(src / archive.name).open('rb') as f:
        copy_bounded(f, archive, LIMIT)
    verifier(tmp, a.version, a.commit, a.rehearsal, target, gh=a.gh)
    return archive   # Extract only this verified private copy, never reopen the download.


def extract(archive, dest, target):
    expected = set(names(target))
    payload = set(names(target)[:2])
    if target.endswith('msvc'):
        with zipfile.ZipFile(archive) as z:
            members = z.infolist()
            need(sorted(m.filename for m in members) == sorted(expected), 'unexpected ZIP entries')
            need(sum(m.file_size for m in members) <= LIMIT, 'expanded ZIP too large')
            for m in members:
                need(stat.S_IFMT(m.external_attr >> 16) in (0, stat.S_IFREG) and not m.external_attr & 0x400,
                     'non-regular ZIP entry')
                if m.filename in payload:
                    with z.open(m) as f:
                        need(copy_bounded(f, dest / m.filename, m.file_size) == m.file_size, 'short ZIP entry')
    else:
        tar = archive.with_name('payload.tar')
        with gzip.open(archive, 'rb') as f:
            copy_bounded(f, tar, LIMIT)
        with tarfile.open(tar, 'r:') as t:
            for m in t:
                need(m.name in expected and m.type in (tarfile.REGTYPE, tarfile.AREGTYPE) and not m.sparse
                     and 0 <= m.size <= LIMIT, 'unexpected tar entry')
                expected.remove(m.name)
                if m.name in payload:
                    with t.extractfile(m) as f:
                        need(copy_bounded(f, dest / m.name, m.size) == m.size, 'short tar entry')
                    (dest / m.name).chmod(0o755)
            need(not expected, 'incomplete tar')


def smoke(path, v):
    data = subprocess.check_output([str(path), '--version'], cwd=path.parent, timeout=15, text=True)
    need(data.strip() == 'acf ' + v, 'staged binary reports wrong version')


def receipt(root, target, rehearsal):
    plain(root, True)
    if os.name != 'nt':
        info = root.stat()
        need(info.st_uid == os.geteuid() and info.st_mode & 0o077 == 0, 'expected a private owned install root')
    plain(root / 'versions', True)
    launcher = plain(root / 'bin', True) / names(target)[0]
    value = json.loads(small(root / 'receipt.json'))
    need(value == dict(schema=1, product='acf', root=str(root), target=target, rehearsal=rehearsal,
                       launcher=digest(launcher)), 'not this managed ACF installation or signature policy')


def generation(root, v, target):
    precedence(v)
    p = plain(root / 'versions' / v, True)
    binary, launcher = names(target)[:2]
    need({e.name for e in p.iterdir()} == {binary, launcher, 'hashes.json'}, 'unexpected generation files')
    h = {n: digest(p / n) for n in (binary, launcher)}
    need(h == json.loads(small(p / 'hashes.json')), 'installed generation changed')
    return h


def active(root):
    vs = small(root / 'active', 512).decode('ascii').splitlines()
    need(1 <= len(vs) <= 2 and len(set(vs)) == len(vs), 'invalid active state')
    for v in vs:
        precedence(v)
    return vs


def switch(root, versions):
    with tempfile.NamedTemporaryFile(dir=root, delete=False) as f:
        tmp = Path(f.name)
    try:
        with tmp.open('wb') as out:
            out.write(('\n'.join(versions) + '\n').encode('ascii'))
            out.flush()
            os.fsync(out.fileno())
        os.replace(tmp, root / 'active')
    finally:
        tmp.unlink(missing_ok=True)


@contextmanager
def locked(root):
    with plain(root / 'update.lock').open('r+b') as f:
        if os.name == 'nt':
            import msvcrt
            msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        yield


def apply(a, verifier, online_snapshot=None):
    root, target = physical(a.root), host()
    binary, launcher = names(target)[:2]
    new = a.action == 'install'
    if new:
        need(root.parent.is_dir() and not os.path.lexists(root), 'install requires a NEW private root')
    else:
        receipt(root, target, a.rehearsal)  # no writes, external verification or staging for unknown installs
    online = a.action in ('online', 'preflight')
    if online:
        need(not a.rehearsal and not a.bundle and not a.commit, 'online upgrade requires the official tag policy')
    if a.action not in ('rollback', 'preflight'):
        precedence(a.version)
    def stage(tmp, old):
        archive = (online_snapshot(a, tmp, target, old[0], verifier) if online
                   else checked_snapshot(a, tmp, target, verifier))
        dest = tmp / 'payload'
        dest.mkdir()
        extract(archive, dest, target)
        smoke(dest / binary, a.version)
        hashes = {name: digest(dest / name) for name in (binary, launcher)}
        (dest / 'hashes.json').write_text(json.dumps(hashes))
        if new:
            root.mkdir(mode=0o700)   # exclusive; do not replace even an empty directory created concurrently
            (root / 'versions').mkdir()
            (root / 'update.lock').write_bytes(b'0')
        with locked(root) if new else nullcontext():  # upgrade already holds the lock
            if new:
                (root / 'bin').mkdir()
                shutil.copy2(dest / launcher, root / 'bin' / binary)
                (root / 'receipt.json').write_text(json.dumps(dict(schema=1, product='acf', root=str(root),
                            target=target, rehearsal=a.rehearsal, launcher=hashes[launcher])))
            final = root / 'versions' / a.version
            if os.path.lexists(final):
                need(generation(root, a.version, target) == hashes, 'version already exists with different contents')
            else:
                dest.rename(final)
            switch(root, [a.version] + old[:1])
    if new:
        with tempfile.TemporaryDirectory(dir=root.parent) as tmp:
            stage(Path(tmp), [])
    else:
        with locked(root):
            receipt(root, target, a.rehearsal)
            old = active(root)
            need(physical(a.running) == root / 'versions' / old[0] / binary, 'not the active managed executable')
            generation(root, old[0], target)
            if a.action == 'preflight':
                return
            if a.action == 'rollback':
                need(len(old) == 2, 'no previous generation')
                generation(root, old[1], target)
                smoke(root / 'versions' / old[1] / binary, old[1])
                switch(root, [old[1]])
            else:
                need(precedence(a.version) > precedence(old[0]), 'upgrade needs a strictly newer version')
                need('-' in old[0].split('+')[0] or '-' not in a.version.split('+')[0], 'stable refuses prerelease')
                with tempfile.TemporaryDirectory(dir=root / 'versions') as tmp:
                    stage(Path(tmp), old)


def managed_main(verifier, online_snapshot, unavailable):
    p = argparse.ArgumentParser()
    p.add_argument('action', choices=('install', 'upgrade', 'rollback', 'online', 'preflight'))
    for option in ('root', 'bundle', 'running'):
        p.add_argument('--' + option, type=Path, required=option == 'root')
    for option in ('version', 'commit', 'gh'):
        p.add_argument('--' + option)
    p.add_argument('--rehearsal', action='store_true')
    a = p.parse_args()
    try:
        apply(a, verifier, online_snapshot)
    except unavailable as e:
        p.exit(75, f'ACF official release unavailable: {e}\n')
    except (OSError, ValueError, KeyError, TypeError, EOFError, subprocess.SubprocessError, tarfile.TarError, zipfile.BadZipFile) as e:
        p.exit(1, f'ACF managed operation refused: {e}\n')
