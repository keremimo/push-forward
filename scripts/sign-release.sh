#!/usr/bin/env bash
# scripts/sign-release.sh -- build the release of this commit into dist/ and sign it.
# For the owner, on the owner's Mac. Needs Go, python3 and minisign 2 (brew install minisign).
# It uploads nothing. minisign asks for the password of the key, this script never sees it.
#
# Usage: EXPECT=<number> scripts/sign-release.sh [private key file ...]
#   EXPECT    the number that the workflow at GitHub shows for this tag. Another number here:
#             stop. Without EXPECT it signs, and says that nothing was compared.
#   key file  default: minisign's own Ed25519 key, ~/.minisign/minisign.key. More than one
#             file: one signature by each (when we change keys, keys/README.md)

set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

die() { echo "error: $*" >&2; exit 1; }

# --- before the build -----------------------------------------------------------

for V in PUSH_HACK_VERSION PUSH_HACK_RELEASE_KEYS PUSH_HACK_UPDATE_URL; do
    [[ -z "${!V:-}" ]] || die "$V is set. PUSH_HACK_... is only for bench builds."
done
[[ "${EXPECT-none}" != "" ]] || die "EXPECT is empty. Give the number from GitHub, or leave EXPECT out."
command -v minisign >/dev/null || die "minisign is not installed: brew install minisign"
for KEY in "$@"; do
    [[ -f "$KEY" ]] || die "no private key at $KEY"
done

VERSION="$(tr -d '[:space:]' < VERSION)"
[[ -n "$VERSION" ]] || die "VERSION is empty"
[[ "$VERSION" != *-bench ]] || die "$VERSION is a bench version. A bench build is never published."
unset UPDATE_URL REPO # only the ones in brand.env count
source ./brand.env
[[ -n "${UPDATE_URL:-}" ]] || die "UPDATE_URL in brand.env is empty: this version could never update."
grep -qE "^## \[${VERSION//./\\.}\]" CHANGELOG.md || die "CHANGELOG.md has no part [$VERSION]."

not_committed() { git status --porcelain --untracked-files=all; }
CHANGES="$(not_committed)"
[[ -z "$CHANGES" ]] || die "changes that are not committed:"$'\n'"$CHANGES"
# Files that git ignores (a private key!) do not show above, but this folder goes into the
# release as it is. package-release.sh leaves out only Python's and the Mac's own.
IGNORED="$(git ls-files --others --ignored --exclude-standard -- remote-script/PushHack | grep -vE '(^|/)(__pycache__/|\.DS_Store$|\._)|\.pyc$' || true)"
[[ -z "$IGNORED" ]] || die "files that are not in git, but would get into the release:"$'\n'"$IGNORED"

TAG="v$VERSION"
AT="$(git rev-parse -q --verify "refs/tags/$TAG^{commit}")" || die "no tag $TAG, but VERSION is $VERSION."
[[ "$AT" == "$(git rev-parse HEAD)" ]] || die "tag $TAG is on another commit: $AT"

# --- build ----------------------------------------------------------------------

OUT="$(mktemp)"
NEW=dist/manifest.json.new
DONE=false
trap 'rm -f "$OUT"; [[ "$DONE" == true ]] || rm -f "$NEW" dist/manifest.json.*.minisig' EXIT
scripts/package-release.sh "$TAG" | tee "$OUT"
NUMBER="$(tail -n 1 "$OUT")"
[[ "$NUMBER" =~ ^[0-9a-f]{64}$ ]] || die "package-release.sh gave no number"
CHANGES="$(not_committed)"
[[ -z "$CHANGES" ]] || die "the committed programs are not what this source makes. install.sh would install other ones than this release. Commit them, and tag that commit:"$'\n'"$CHANGES"

PROGRAM=hacks/push-manager/push-manager
CHECK=hacks/push-manager/build/release-check
make -C hacks/push-manager release-check
echo "Keys in this version:"
"$CHECK" "$PROGRAM" || die "not signed."

echo "Number of this build: $NUMBER"
if [[ -n "${EXPECT:-}" && "$EXPECT" != "$NUMBER" ]]; then
    die "GitHub has another number: $EXPECT. Something in the two builds differs. Do not sign, find out what."
fi

# --- sign -----------------------------------------------------------------------

SIGNATURES=()
sign() { # minisign's arguments for the key
    minisign "$@" -S -m dist/manifest.json -x "$NEW" || die "minisign did not sign."
    local number file
    number="$("$CHECK" "$PROGRAM" dist/manifest.json "$NEW")" || die "a Push would refuse this signature. It is deleted."
    file="dist/manifest.json.$number.minisig"
    [[ ! -e "$file" ]] || die "key $number was given twice."
    mv "$NEW" "$file"
    SIGNATURES+=("$file")
}
if [[ $# -eq 0 ]]; then
    sign -E # -E: the Ed25519 key, not minisign 2's other kind. minisign takes it only without -s
fi
for KEY in "$@"; do
    sign -s "$KEY"
done
DONE=true

# --- what is left ---------------------------------------------------------------

PAGE="your repo at GitHub, Releases, Draft a new release"
[[ -z "${REPO:-}" ]] || PAGE="https://github.com/$REPO/releases/new?tag=$TAG"
echo
echo "Signed. Nothing was uploaded."
if [[ -z "${EXPECT:-}" ]]; then
    echo "The number was not compared with GitHub's. Before you publish, look at the workflow run of"
    echo "$TAG. It must show: $NUMBER"
fi
echo
echo "Next steps:"
echo "1. Open $PAGE"
echo "2. Choose the tag $TAG, and add these files:"
printf '   %s\n' "$PWD/dist/${SLUG}-${VERSION}.tar.gz" "$PWD/dist/manifest.json" "${SIGNATURES[@]/#/$PWD/}"
[[ "$VERSION" != *-* ]] || echo "3. Tick \"Set as a pre-release\"."
echo "4. Save it as a draft, look at the files once more, then publish. It cannot be changed after that."
