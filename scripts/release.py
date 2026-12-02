"""Build metadata and portable archives for ACF. Run from the ACF repository root."""
import argparse
import hashlib
import json
import subprocess
import tarfile
import zipfile
from pathlib import Path


TARGETS = {
    "x86_64-unknown-linux-gnu": ("acf", ".tar.gz"),
    "x86_64-pc-windows-msvc": ("acf.exe", ".zip"),
}
DIST = Path("dist")


def version():
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--no-deps", "--locked", "--format-version", "1",
    ]))
    return next(pkg["version"] for pkg in metadata["packages"] if pkg["name"] == "acf")


def asset(target, ver):
    return DIST / f"acf-{ver}-{target}{TARGETS[target][1]}"


def package(target, ver):
    name, ext = TARGETS[target]
    binary = Path("target", target, "release", name)
    # Run the native binary, not a sibling build or a Cargo-installed copy.
    if subprocess.check_output([str(binary.resolve()), "--version"], text=True).strip() != f"acf {ver}":
        raise SystemExit("built binary version differs from Cargo metadata")
    installer = "install.ps1" if ext == ".zip" else "install.sh"
    launcher = binary.with_name('acf-launcher' + binary.suffix)
    subprocess.run(['rustc', '--edition=2024', '--target', target, '-C', 'opt-level=s',
                    'scripts/launcher.rs', '-o', str(launcher)], check=True)
    files = [binary, launcher, Path("LICENSE"), Path("README.md"), Path("scripts", installer)]
    if any(p.is_symlink() or not p.is_file() for p in files):
        raise SystemExit("archive inputs must be regular files")
    DIST.mkdir(exist_ok=True)
    output = asset(target, ver)
    if ext == ".zip":
        with zipfile.ZipFile(output, "x", compression=zipfile.ZIP_DEFLATED) as archive:
            for path in files:
                archive.write(path, path.name)
    else:
        with tarfile.open(output, "x:gz") as archive:
            for path in files:
                archive.add(path, arcname=path.name, recursive=False)
    print(output)


def inventory(ver, commit):
    # Only accept the exact matrix; never hand a partial set to the draft job.
    expected = {asset(target, ver) for target in TARGETS}
    if set(DIST.iterdir()) != expected or not all(p.is_file() for p in expected):
        raise SystemExit("dist/ does not contain exactly the expected release archives")
    assets = {}
    checksums = []
    for target, (binary, _) in TARGETS.items():
        path = asset(target, ver)
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        assets[target] = dict(file=path.name, bytes=path.stat().st_size, sha256=digest, bins=[binary])
        checksums.append(f"{digest}  {path.name}\n")
    manifest = dict(schema=1, product="acf", version=ver, tag=f"v{ver}", commit=commit, assets=assets)
    (DIST / "release.json").write_bytes((json.dumps(manifest, indent=2) + "\n").encode())
    (DIST / "SHA256SUMS").write_bytes("".join(checksums).encode())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subs = parser.add_subparsers(dest="command", required=True)
    subs.add_parser("version").add_argument("--tag", help="reject tags other than v<Cargo version>")
    subs.add_parser("package").add_argument("target", choices=TARGETS)
    subs.add_parser("inventory").add_argument("--commit", required=True)
    args = parser.parse_args()
    ver = version()
    if args.command == "version":
        if args.tag is not None and args.tag != f"v{ver}":
            parser.error(f"tag must be v{ver}, got {args.tag!r}")
        print(ver)
    elif args.command == "package":
        package(args.target, ver)
    else:
        inventory(ver, args.commit)


if __name__ == "__main__":
    main()
