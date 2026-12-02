"""Verify an ACF archive before extraction. Use a trusted copy of this script and gh."""
import argparse
import hashlib
import json
import re
import subprocess
import tempfile
from pathlib import Path

REPO = 'v-cli/acf'
WORKFLOW = '.github/workflows/release.yml'
TARGETS = {
    'x86_64-unknown-linux-gnu': ('acf', '.tar.gz'),
    'x86_64-pc-windows-msvc': ('acf.exe', '.zip'),
}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def regular(path):
    require(not path.is_symlink() and path.is_file(), f'expected a regular file: {path.name}')
    return path


def verified_manifest(directory, version, commit, rehearsal=False, target=None, gh='gh', timeout=90):
    # Both expected values must come from the trusted tag/run, never the download.
    require(re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?', version), 'invalid expected version')
    require(re.fullmatch(r'[0-9a-f]{40}', commit), 'expected a full Git commit SHA')
    require(target is None or target in TARGETS, 'unsupported target')
    ref = 'refs/heads/main' if rehearsal else f'refs/tags/v{version}'
    path = regular(directory / 'release.json')
    require(path.stat().st_size <= 65536, 'oversized manifest')
    raw = path.read_bytes()
    bundle = regular(directory / 'release.json.sigstore.json').resolve()
    require(bundle.stat().st_size <= 1024 * 1024, 'oversized attestation')
    # Verify the same bytes that will be parsed. Never execute or extract a download here.
    with tempfile.TemporaryDirectory() as tmp:
        subject = Path(tmp, 'release.json')
        subject.write_bytes(raw)
        subprocess.run([gh, 'attestation', 'verify', str(subject), '--bundle', str(bundle),
                        '--repo', REPO, '--hostname', 'github.com', '--cert-identity',
                        f'https://github.com/{REPO}/{WORKFLOW}@{ref}',
                        '--source-ref', ref, '--source-digest', commit, '--deny-self-hosted-runners',
                        '--cert-oidc-issuer', 'https://token.actions.githubusercontent.com',
                        '--predicate-type', 'https://slsa.dev/provenance/v1'], check=True, cwd=tmp, timeout=timeout)

    manifest = json.loads(raw)
    require(isinstance(manifest, dict) and type(manifest.get('schema')) is int and manifest['schema'] == 1
            and manifest.get('product') == 'acf' and manifest.get('version') == version
            and manifest.get('tag') == f'v{version}' and manifest.get('commit') == commit,
            'signed manifest does not match the requested ACF release')
    assets = manifest.get('assets')
    require(isinstance(assets, dict) and set(assets) == set(TARGETS), 'unexpected target matrix')
    for triple, (binary, ext) in TARGETS.items():
        entry = assets[triple]
        filename = f'acf-{version}-{triple}{ext}'
        require(isinstance(entry, dict) and entry.get('file') == filename and entry.get('bins') == [binary]
                and type(entry.get('bytes')) is int and entry['bytes'] > 0
                and isinstance(entry.get('sha256'), str) and re.fullmatch('[0-9a-f]{64}', entry['sha256']),
                f'invalid signed asset metadata for {triple}')
    return assets


def verify(directory, version, commit, rehearsal=False, target=None, gh='gh', obtain_archive=None):
    assets = verified_manifest(directory, version, commit, rehearsal, target, gh)
    # Only signed, fully validated metadata can authorize the online caller to fetch bytes.
    for triple in ([target] if target is not None else TARGETS):
        entry = assets[triple]
        filename = entry['file']
        if obtain_archive is not None:
            obtain_archive(filename, entry['bytes'])
        archive = regular(directory / filename)
        require(archive.stat().st_size == entry['bytes'], f'wrong size: {filename}')
        digest = hashlib.sha256()
        with archive.open('rb') as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b''):
                digest.update(block)
        require(digest.hexdigest() == entry['sha256'], f'wrong SHA-256: {filename}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--version', required=True, help='expected Cargo SemVer')
    parser.add_argument('--commit', required=True, help='trusted full tag commit or rehearsal run headSha')
    parser.add_argument('--target', choices=TARGETS, help='verify one downloaded archive (default: both)')
    parser.add_argument('--rehearsal', action='store_true', help='require main provenance INSTEAD OF a release tag')
    args = parser.parse_args()
    try:
        verify(args.directory, args.version, args.commit, args.rehearsal, args.target)
    except (OSError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(1, f'Verification failed: {error}\n')
    print('Verified ACF ' + ('rehearsal' if args.rehearsal else 'tag build') + f' {args.version} ({args.commit})')
