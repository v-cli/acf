"""Official transport for authorized upgrades and separately opted-in, metadata-only notices."""
import json
import re
import ssl
import time
from http.client import HTTPException
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlsplit
from urllib.request import HTTPRedirectHandler, HTTPSHandler, ProxyHandler, Request, build_opener

API = 'https://api.github.com/repos/v-cli/acf'
DOWNLOAD = 'https://github.com/v-cli/acf/releases/download/'
META_LIMIT = 2 * 1024 * 1024
ARCHIVE_LIMIT = 96 * 1024 * 1024


class OfficialUnavailable(ValueError):
    """Transient failure; the running generation has not changed."""


class AssetRedirect(HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        dest = urlsplit(newurl)
        if (not req.full_url.startswith(DOWNLOAD) or dest.scheme != 'https' or dest.netloc not in
                ('release-assets.githubusercontent.com', 'objects.githubusercontent.com')):
            raise ValueError('unexpected official release redirect')
        return super().redirect_request(req, fp, code, msg, headers, newurl)


class OfficialHTTP:
    def __init__(self, budget=120):
        # No shell proxy, credentials, local git configuration, TLS key log, or source override.
        tls = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        tls.load_default_certs()
        self.opener = build_opener(ProxyHandler({}), HTTPSHandler(context=tls), AssetRedirect())
        self.deadline = time.monotonic() + budget

    def get(self, url, limit, dest=None, exact=False):
        def remaining():
            left = self.deadline - time.monotonic()
            if left <= 0:
                raise OfficialUnavailable('official release fetch timed out')
            return min(10, left)
        req = Request(url, headers={'User-Agent': 'acf-managed-updater', 'Accept-Encoding': 'identity'})
        try:
            with self.opener.open(req, timeout=remaining()) as response:
                length = response.headers.get('Content-Length')
                if response.status != 200 or (length is not None and not 0 <= int(length) <= limit):
                    raise ValueError('unexpected release response or size')
                if exact and length is not None and int(length) != limit:
                    raise ValueError('response size differs from signed size')
                def blocks():
                    total = 0
                    while True:
                        remaining()
                        block = response.read1(min(128 * 1024, limit - total + 1))
                        if not block:
                            if exact and total != limit:
                                raise ValueError('truncated release archive')
                            return
                        total += len(block)
                        if total > limit:
                            raise ValueError('release response exceeded size limit')
                        yield block
                if dest is None:
                    return json.loads(b''.join(blocks()))
                with dest.open('xb') as f:
                    for block in blocks():
                        f.write(block)
        except HTTPError as e:
            # Never print a remote response body or an expiring URL.
            e.close()
            kind = OfficialUnavailable if e.code in (403, 408, 429) or 500 <= e.code <= 599 else ValueError
            raise kind(f'official release service returned HTTP {e.code}') from None
        except (URLError, HTTPException, TimeoutError):
            raise OfficialUnavailable('could not fetch official release') from None


def tag_commit(get, encoded, tag):
    ref = get(f'{API}/git/ref/tags/{encoded}', 65536)
    if ref['ref'] != 'refs/tags/' + tag:
        raise ValueError('wrong official tag ref')
    obj = ref['object']
    for _ in range(8):
        sha = obj['sha']
        if not isinstance(sha, str) or not re.fullmatch('[a-f0-9]{40}', sha):
            raise ValueError('invalid Git object ID')
        if obj['type'] == 'commit':
            return sha
        if obj['type'] != 'tag':
            raise ValueError('expected a commit or annotated tag')
        tagged = get(f'{API}/git/tags/{sha}', 65536)
        if tagged['sha'] != sha:
            raise ValueError('wrong annotated tag object')
        obj = tagged['object']
    raise ValueError('too many nested annotated tags')


def official_metadata(version, tmp, target, current, get):
    # Callers validate SemVer and ordering before constructing paths or selecting a candidate.
    tag = 'v' + version
    encoded = quote(tag, safe='')
    release = get(f'{API}/releases/tags/{encoded}', META_LIMIT)
    if (release['tag_name'] != tag or release['draft'] is not False or type(release['prerelease']) is not bool
            or ('-' not in current.split('+')[0] and release['prerelease'])):
        raise ValueError('ineligible official release')
    ext = '.zip' if target.endswith('msvc') else '.tar.gz'
    archive = f'acf-{version}-{target}{ext}'
    base = DOWNLOAD + encoded + '/'
    for name in ('release.json', 'release.json.sigstore.json', archive):
        matches = [x for x in release['assets'] if x['name'] == name]
        if len(matches) != 1 or matches[0]['state'] != 'uploaded':
            raise ValueError(f'missing or ambiguous official asset: {name}')
    sha = tag_commit(get, encoded, tag)  # never trust target_commitish or a SHA from the manifest
    for name, limit in [('release.json', 65536), ('release.json.sigstore.json', 1024 * 1024)]:
        get(base + name, limit, tmp / name)
    return sha, archive, base


def notice_manifest(tmp, version, current, target, gh, verifier):
    sha, archive, _ = official_metadata(version, tmp, target, current, OfficialHTTP(12).get)
    entry = verifier(tmp, version, sha, rehearsal=False, target=target, gh=gh, timeout=8)[target]
    if entry['file'] != archive or not 0 < entry['bytes'] <= ARCHIVE_LIMIT:
        raise ValueError('unsupported signed notice asset')


def official_snapshot(a, tmp, target, current, verifier):
    get = OfficialHTTP().get
    sha, archive, base = official_metadata(a.version, tmp, target, current, get)
    def obtain(name, signed_bytes):
        if name != archive or not 0 < signed_bytes <= ARCHIVE_LIMIT:
            raise ValueError('unsupported signed asset or size')
        get(base + quote(name, safe=''), signed_bytes, tmp / name, exact=True)
    verifier(tmp, a.version, sha, rehearsal=False, target=target, gh=a.gh, obtain_archive=obtain)
    return tmp / archive
