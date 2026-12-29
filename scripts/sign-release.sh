#!/usr/bin/env bash
# scripts/sign-release.sh -- build the release of this commit into dist/ and sign it.
# For the owner, on the owner's Mac. Needs Docker, Rust, git, python3 and minisign 2 (brew install minisign).
# It uploads nothing. minisign asks for the password of the key, this script never sees it.
#
# It clones the tagged commit into a private temp folder, builds, checks and signs there, and
# copies the finished files to dist/. So what others do in this folder meanwhile, and changes
# that git does not show, cannot get into the release.
#
# Usage: EXPECT=<number> scripts/sign-release.sh [private key file ...]
#   EXPECT    the number that the workflow at GitHub shows for this tag. Another number here:
#             stop. Without EXPECT it signs, and says that nothing was compared.
#   key file  default: minisign's own Ed25519 key, ~/.minisign/minisign.key. More than one
#             file: one signature by each (when we change keys, keys/README.md)

set -euo pipefail
{ # bash reads up to the last } first: this file can change while it runs

die() { echo "error: $*" >&2; exit 1; }

# --- before the build -----------------------------------------------------------

KEYS=()
for KEY in "$@"; do
    [[ "$KEY" == /* ]] || KEY="$PWD/$KEY" # before cd
    KEYS+=("$KEY")
done
if [[ -n "${MINISIGN_CONFIG_DIR:-}" && "$MINISIGN_CONFIG_DIR" != /* ]]; then
    export MINISIGN_CONFIG_DIR="$PWD/$MINISIGN_CONFIG_DIR" # minisign runs in another folder
fi
[[ $# -gt 0 ]] || KEYS=("${MINISIGN_CONFIG_DIR:-$HOME/.minisign}/minisign.key")
# GIT_DIR and the like: git would work in another repo than this folder
# shellcheck disable=SC2046
unset $(git rev-parse --local-env-vars)
cd "$(dirname "${BASH_SOURCE[0]}")/.."
ROOT="$(pwd -P)"

# An older signed release must not look like the new one if we stop
rm -f dist/manifest.json.*.minisig

for V in PUSH_HACK_VERSION PUSH_HACK_RELEASE_KEYS PUSH_HACK_UPDATE_URL; do
    [[ -z "${!V:-}" ]] || die "$V is set. PUSH_HACK_... is only for bench builds."
done
[[ "${EXPECT-none}" != "" ]] || die "EXPECT is empty. Give the number from GitHub, or leave EXPECT out."
command -v minisign >/dev/null || die "minisign is not installed: brew install minisign"

# Also behind a link, or written with other upper and lower case
in_repo() {
    python3 -Ic '
import os, sys
root, at = sys.argv[1], os.path.realpath(sys.argv[2])
while at != os.path.dirname(at):
    at = os.path.dirname(at)
    if os.path.samefile(at, root):
        print("yes")
        break
' "$ROOT" "$1"
}
for KEY in "${KEYS[@]}"; do
    [[ -f "$KEY" ]] || die "no private key at $KEY"
    WHERE="$(in_repo "$KEY")"
    [[ -z "$WHERE" ]] || die "the private key $KEY is inside the repo. Move it out."
done
# Any other one: in git, new, or ignored. Not in what cargo downloaded for the builds: a crate has a public one
FOUND="$(git ls-files --cached --others -- ':(icase)*.key' | grep -vE '^hacks/push-manager/daemon/src/update/tests/sign/test-only-[a-z0-9]+\.key$|^(hacks/push-(manager|catalog|display)/)?build/cargo/registry/' || true)"
[[ -z "$FOUND" ]] || die "private keys in the repo. Move them out:"$'\n'"$FOUND"

CHANGES="$(git status --porcelain --untracked-files=all)"
[[ -z "$CHANGES" ]] || die "changes that are not committed:"$'\n'"$CHANGES"

# From here on only this commit counts, not the files in this folder
HEAD="$(git rev-parse HEAD)"
VERSION="$(git show "$HEAD:VERSION" | tr -d '[:space:]')"
[[ -n "$VERSION" ]] || die "VERSION is empty"
[[ "$VERSION" != *-bench ]] || die "$VERSION is a bench version. A bench build is never published."
TAG="v$VERSION"
COMMIT="$(git rev-parse -q --verify "refs/tags/$TAG^{commit}")" || die "no tag $TAG, but VERSION is $VERSION."
[[ "$COMMIT" == "$HEAD" ]] || die "tag $TAG is on another commit: $COMMIT"

# A Push with the higher number would take this release, but its files in /etc are for a later one.
# Releases before the number, and tags without releasemeta.json, count as 0.
layout_of() { # <commit>
    { git show "$1:releasemeta.json" 2>/dev/null || echo '{}'; } | python3 -Ic '
import json, sys
n = json.load(sys.stdin).get("layout", 0)
print(n if type(n) is int and n >= 0 else sys.exit(1))' 2>/dev/null
}
LAYOUT="$(layout_of "$COMMIT")" && [[ "$LAYOUT" -gt 0 ]] || die "releasemeta.json has no good layout number."
TAGS="$(git tag -l 'v*')"
for OLD in $TAGS; do
    [[ "$OLD" != "$TAG" ]] || continue
    N="$(layout_of "refs/tags/$OLD")" || die "cannot read the layout number of $OLD."
    [[ "$LAYOUT" -ge "$N" ]] || die "layout $LAYOUT is smaller than the $N of $OLD. The number in releasemeta.json never goes down."
done

# --- a private copy of the tag --------------------------------------------------

DONE=false
WORK=
cleanup() {
    trap '' HUP INT TERM # one more Ctrl-C must not stop this
    cd /
    [[ "$DONE" == true ]] || rm -f "${ROOT:?}"/dist/manifest.json.*.minisig
    [[ -z "$WORK" ]] || rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM
WORK="$(mktemp -d "${TMPDIR:-/tmp}/sign-release.XXXXXX")" # only we can read it
# No hooks of the user in the copy: they could change a file. In its own config, so for all git there.
git clone -q --no-checkout --no-hardlinks --template= -c core.hooksPath=/dev/null "$ROOT" "$WORK/src"
cd "$WORK/src"
git checkout -q --detach "$COMMIT"
[[ "$(git rev-parse HEAD)" == "$COMMIT" ]] || die "the copy is not commit $COMMIT"

unset UPDATE_URL REPO # only the ones in brand.env count
source ./brand.env
[[ -n "${UPDATE_URL:-}" ]] || die "UPDATE_URL in brand.env is empty: this version could never update."
grep -qE "^## \[${VERSION//./\\.}\]" CHANGELOG.md || die "CHANGELOG.md has no part [$VERSION]."

# --- build ----------------------------------------------------------------------

scripts/package-release.sh "$TAG" | tee "$WORK/out"
NUMBER="$(tail -n 1 "$WORK/out")"
[[ "$NUMBER" =~ ^[0-9a-f]{64}$ ]] || die "package-release.sh gave no number"
cp dist/manifest.json "$WORK/manifest.json"
CHANGES="$(git status --porcelain --untracked-files=all)"
[[ -z "$CHANGES" ]] || die "the committed programs are not what this source makes. install.sh would install other ones than this release. Commit them, and tag that commit:"$'\n'"$CHANGES"

# Its own folder for cargo: nothing that others built. RELEASE_CHECK_TARGET: only sign_test.sh, to save time
CARGO_TARGET_DIR="${RELEASE_CHECK_TARGET:-$WORK/target}" make -C hacks/push-manager release-check
CHECK="$WORK/release-check"
cp hacks/push-manager/build/release-check "$CHECK"
echo "Keys in this version:"
"$CHECK" dist "$NUMBER" || die "not signed."

echo "Number of this build: $NUMBER"
if [[ -n "${EXPECT:-}" && "$EXPECT" != "$NUMBER" ]]; then
    die "GitHub has another number: $EXPECT. Something in the two builds differs. Do not sign, find out what."
fi

# --- sign -----------------------------------------------------------------------

# Still what was built and compared? Right before and right after minisign
same() {
    cmp -s "$WORK/manifest.json" dist/manifest.json && "$CHECK" dist "$NUMBER" >/dev/null ||
        die "the files changed since the build. Not signed."
}
NEW="$WORK/new.minisig"
SIGNATURES=()
sign() { # minisign's arguments for the key
    same
    minisign "$@" -S -m dist/manifest.json -x "$NEW" || die "minisign did not sign."
    same
    local number file
    number="$("$CHECK" dist "$NUMBER" "$NEW")" || die "a Push would refuse this signature. It is deleted."
    file="manifest.json.$number.minisig"
    [[ ! -e "dist/$file" ]] || die "key $number was given twice."
    mv "$NEW" "dist/$file"
    SIGNATURES+=("$file")
}
if [[ $# -eq 0 ]]; then
    sign -E # -E: the Ed25519 key, not minisign 2's other kind. minisign takes it only without -s
else
    for KEY in "${KEYS[@]}"; do
        sign -s "$KEY"
    done
fi

# --- to dist/ -------------------------------------------------------------------

ARCHIVE="${SLUG}-${VERSION}.tar.gz"
rm -rf "${ROOT:?}/dist"
mkdir "$ROOT/dist"
cp "dist/$ARCHIVE" dist/manifest.json "$ROOT/dist/"
for FILE in "${SIGNATURES[@]}"; do
    cp "dist/$FILE" "$ROOT/dist/"
    "$CHECK" "$ROOT/dist" "$NUMBER" "$ROOT/dist/$FILE" >/dev/null || die "dist/ changed while the files were copied. Run this again."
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
printf '   %s\n' "$ROOT/dist/$ARCHIVE" "$ROOT/dist/manifest.json" "${SIGNATURES[@]/#/$ROOT/dist/}"
[[ "$VERSION" != *-* ]] || echo "3. Tick \"Set as a pre-release\"."
echo "4. Save it as a draft, look at the files once more, then publish. It cannot be changed after that."
exit
}
