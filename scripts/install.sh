#!/bin/sh
# Offline installer for an already verified and extracted ACF release archive.
set -eu
if [ "$#" -ne 1 ]; then
    echo 'usage: sh install.sh /absolute/path/to/NEW-install-directory' >&2
    exit 2
fi
case $1 in /*) ;; *) echo 'install directory must be absolute' >&2; exit 2 ;; esac
src=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
# Require a fresh directory. Never replace a Cargo/system installation or change PATH.
mkdir -p -- "$(dirname -- "$1")"
mkdir -- "$1"
install -m 755 -- "$src/acf" "$1/acf"
install -m 644 -- "$src/LICENSE" "$src/README.md" "$1/"
printf 'Installed %s/acf. Add %s to your user PATH if desired.\n' "$1" "$1"
