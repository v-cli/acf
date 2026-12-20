#!/usr/bin/env bash
# Require both the tag and its commit to be signed by the configured release key.
set -euo pipefail

tag=${1:?expected a full release tag ref}
main=${2:?expected the trusted main ref}
[[ $tag == refs/tags/v* ]] || { echo 'Expected a version tag ref' >&2; exit 1; }

# Accept a single public key only (optional trailing comment). Do not allow the
# Actions variable to supply allowed-signers options or more signer entries.
key=${ACF_RELEASE_SIGNING_KEY:-}
if [[ $key == *$'\n'* || $key == *$'\r'* || ! $key =~ ^ssh-ed25519[[:blank:]]+([A-Za-z0-9+/]+={0,2})([[:blank:]].*)?$ ]]; then
  echo 'ACF_RELEASE_SIGNING_KEY must contain one ssh-ed25519 public key' >&2
  exit 1
fi
key_blob=${BASH_REMATCH[1]}
allowed_signers=$(mktemp)
trap 'rm -f -- "$allowed_signers"' EXIT
printf 'acf-release namespaces="git" ssh-ed25519 %s\n' "$key_blob" > "$allowed_signers"

# An annotated tag must point directly to the checkout's commit on main.
test "$(git cat-file -t "$tag")" = tag || { echo 'Expected an annotated version tag' >&2; exit 1; }
commit=$(git rev-parse --verify "$tag^{commit}")
test "$(git for-each-ref --format='%(*objectname)' "$tag")" = "$commit"
test "$(git rev-parse HEAD)" = "$commit"
git merge-base --is-ancestor "$commit" "$main" || { echo 'Release commit is not on main' >&2; exit 1; }

verify=(git -c gpg.ssh.allowedSignersFile="$allowed_signers" -c gpg.openpgp.program=false -c gpg.x509.program=false)
"${verify[@]}" verify-tag "$tag"
"${verify[@]}" verify-commit "$commit"
