#!/usr/bin/env bash
# Publishes this app's release on GitHub: creates the v<version> release (or
# reuses an existing one) and uploads the given files together with a fresh
# SHA256SUMS of exactly those files and its PGP signature (RaijinHub key).
#   scripts/publish-release.sh <version> <file> [<file> ...]
# The release notes are generated from the file names; NOTES_FILE=<path>
# replaces them, TARGET=<ref> points the tag at a commit (gh release create
# otherwise tags the default branch). Runs on bob: gh logged in as gitraijin,
# the PGP key in ~/.raijin-keys (RAIJIN_KEYS overrides that directory).
set -euo pipefail
version=${1:?version}
shift
[ $# -gt 0 ] || { echo "usage: $0 <version> <file> [<file> ...]" >&2; exit 1; }
tag=v$version
keys=${RAIJIN_KEYS:-$HOME/.raijin-keys}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for f in "$@"; do
  [ -f "$f" ] || { echo "missing file: $f" >&2; exit 1; }
  cp "$f" "$work/"
done
( cd "$work" && sha256sum -- * > SHA256SUMS )
gpg --homedir "$keys/gnupg" --batch --yes --pinentry-mode loopback \
  --passphrase-file "$keys/release-signing.pass" \
  --armor --detach-sign --output "$work/SHA256SUMS.asc" "$work/SHA256SUMS"

# Generated notes: the app name from the repo, its download page.
repo=$(basename "$(git remote get-url origin)" .git)
case "$repo" in
  Fujin-Air) name="Fujin Air"; page="https://raijinhub.com/fujin/" ;;
  Fujin-Air-Desktop) name="Fujin Air Desktop"; page="https://raijinhub.com/fujin/#desktop" ;;
  Kinko) name="Kinko"; page="https://raijinhub.com/kinko/" ;;
  Raijin-Wallet) name="Raijin Wallet"; page="https://raijinhub.com/download/" ;;
  *) name="$repo"; page="" ;;
esac
if [ -n "${NOTES_FILE:-}" ] && [ -f "$NOTES_FILE" ]; then
  cp "$NOTES_FILE" "$work/notes.txt"
else
  {
    echo "$name $version."
    echo
    echo "Packages:"
    for f in "$work"/*; do
      b=$(basename "$f")
      case "$b" in SHA256SUMS* | notes.txt) continue ;; esac
      echo "- $b"
    done
    echo
    [ -n "$page" ] && echo "Download page: $page"
    echo "Integrity: SHA256SUMS.asc is the PGP signature (\"RaijinHub Releases\" key) of SHA256SUMS, which lists exactly these files."
  } > "$work/notes.txt"
fi

# GitHub wants a full SHA or a ref name for the target, not an abbreviated SHA.
target=()
if [ -n "${TARGET:-}" ]; then
  target_sha=$(git rev-parse "${TARGET}^{commit}") || { echo "TARGET is no commit of this repo: $TARGET" >&2; exit 1; }
  target=(--target "$target_sha")
fi
if gh release view "$tag" >/dev/null 2>&1; then
  echo "release $tag already exists, uploading to it"
  gh release upload "$tag" "$work"/* --clobber
else
  gh release create "$tag" "$work"/* --title "$name $version" --notes-file "$work/notes.txt" "${target[@]}"
fi
gh release view "$tag" --json tagName,assets --jq '"\(.tagName): \([.assets[].name] | join(", "))"'
