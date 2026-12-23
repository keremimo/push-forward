#!/bin/bash
# Test sign-release.sh in a clone of its own, with keys made here. Needs Go, make, git, python3.
# With the real minisign: MINISIGN=/path/to/minisign (version 2). Else a stand-in signs.
# Run: make test-scripts
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
R=$(cd "$(mktemp -d)" && pwd)
trap 'rm -rf "$R"' EXIT
unset PUSH_HACK_VERSION PUSH_HACK_RELEASE_KEYS PUSH_HACK_UPDATE_URL EXPECT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t.invalid
C=$R/repo
CASE=setup
fail() { echo "FAIL: $CASE: $*"; tail -n 30 "$R/out" 2>/dev/null; exit 1; }
has() { grep -qF -- "$1" "$R/out"; }

# --- the clone: our files as they are now, with an address, a key and a changelog ---
mkdir "$C" "$R/bin" "$R/keys"
(cd "$REPO" && git ls-files -coz --exclude-standard -- VERSION brand.env CHANGELOG.md releasemeta.json .go-version \
    .gitignore Makefile keys core lib scripts remote-script hacks/push-manager hacks/push-catalog/{Makefile,hack.json,push-catalog,push-catalog.sh,src} \
    hacks/push-display/{push_hook.so,start-guard,guard-watch,known-os,src/push_hook.c} |
    COPYFILE_DISABLE=1 tar --null -T - -cf -) | tar -xf - -C "$C" || fail copy
TESTKEYS=$C/hacks/push-manager/src/update/testdata/sign
mkdir "$C/hacks/push-manager/src/standin"
cp "$REPO/scripts/test/minisign_standin.go" "$C/hacks/push-manager/src/standin/main.go"
if [ -n "${MINISIGN:-}" ]; then
    ln -s "$MINISIGN" "$R/bin/minisign"
else
    (cd "$C/hacks/push-manager/src" && go build -o "$R/bin/minisign" ./standin) || fail "stand-in"
fi
rm -r "$C/hacks/push-manager/src/standin"
PATH=$R/bin:$PATH
export MINISIGN_CONFIG_DIR=$R/keys
for K in minisign second other; do
    minisign -G -E -W -p "$R/$K.pub" -s "$R/keys/$K.key" >"$R/out" 2>&1 || fail "key $K"
done
# number of a key: bytes 3 to 10, from the last to the first
number() { python3 -Ic 'import base64, sys; print(base64.b64decode(open(sys.argv[1]).read().split("\n")[1])[2:10][::-1].hex().upper())' "$1"; }
KEY=$(number "$R/minisign.pub")
SECOND=$(number "$R/second.pub")
V=7.8.9-rc.1
cd "$C" || exit 1
set_brand() { sed "s|^$1=.*|$1=\"$2\"|" brand.env >"$R/b" && cat "$R/b" >brand.env; }
programs() { make -C hacks/push-manager >"$R/out" 2>&1 && make -C hacks/push-catalog >>"$R/out" 2>&1 || fail make; }
commit() { git add -A && git commit -qm x || fail "commit"; }
tag() { git tag -f "v$V" >/dev/null; }
sign() { bash scripts/sign-release.sh "$@" >"$R/out" 2>&1 </dev/null; }
# refuses TEXT [ARGUMENT...]
refuses() {
    sign "${@:2}" && fail "exit 0"
    has "$1" || fail "does not say '$1'"
    [ -z "$(ls dist/*.minisig* dist/*.new 2>/dev/null)" ] || fail "signature left behind"
}
early() { refuses "$@"; has "Building" && fail "stops only after the build"; }

git init -q . || fail init
echo $V >VERSION
set_brand UPDATE_URL https://updates.invalid/list
set_brand REPO somebody/something
printf '# Changelog\n\n## [%s] - 2026-12-23\n\n- x\n' $V >CHANGELOG.md
cp "$R/minisign.pub" keys/release.pub
cp "$R/second.pub" keys/spare.pub
programs
commit
tag

CASE="good"
sign || fail "exit $?"
SHA=$(sed -n 's/^Number of this build: //p' "$R/out")
[[ $SHA =~ ^[0-9a-f]{64}$ ]] || fail "number '$SHA'"
[ "$(cd dist && echo *)" = "manifest.json manifest.json.$KEY.minisig $(basename dist/*.tar.gz)" ] || fail "dist/ has $(ls dist)"
[ "$(basename dist/*.tar.gz)" = "$(. ./brand.env && echo "$SLUG")-$V.tar.gz" ] || fail "name of the archive"
[ -z "$(git status --porcelain)" ] || fail "changes the repo: $(git status --porcelain)"
CHECK=hacks/push-manager/build/release-check
PROGRAM=hacks/push-manager/push-manager
SIG=dist/manifest.json.$KEY.minisig
[ "$($CHECK $PROGRAM dist/manifest.json "$SIG")" = "$KEY" ] || fail "signature does not pass"
[ -z "${MINISIGN:-}" ] || minisign -V -H -p keys/release.pub -m dist/manifest.json -x "$SIG" >"$R/out2" || fail "minisign says no"
has "not compared" || fail "does not say that EXPECT was missing"
sign && has "releases/new" && has "draft" || fail "no next steps"
sed 's/built_at/built_aT/' dist/manifest.json >"$R/changed.json"
$CHECK $PROGRAM "$R/changed.json" "$SIG" >/dev/null 2>&1 && fail "changed manifest passes"
$CHECK hacks/push-catalog/push-catalog dist/manifest.json "$SIG" >/dev/null 2>&1 && fail "program without the key passes"

CASE="EXPECT"
EXPECT=$SHA sign || fail "same number: exit $?"
has "not compared" && fail "says not compared"
EXPECT=${SHA/[0-9]/x} refuses "GitHub has another number"
EXPECT='' early "EXPECT"

CASE="two keys"
sign "$R/keys/minisign.key" "$R/keys/second.key" || fail "exit $?"
[ -s "$SIG" ] && [ -s "dist/manifest.json.$SECOND.minisig" ] || fail "dist/ has $(ls dist)"

CASE="key is not in the program"
refuses "is not built into this version" "$R/keys/other.key"
refuses "is not built into this version" "$R/keys/minisign.key" "$R/keys/other.key"

CASE="test key"
refuses "is not built into this version" "$TESTKEYS/test-only-release.key"
early "no private key" "$R/keys/none.key"

CASE="changes not committed"
echo >>README.md
early "not committed"
rm README.md
echo >>VERSION
early "not committed"
git checkout -q .
touch remote-script/PushHack/x.log # git does not show it, but it would get into the archive
early "remote-script/PushHack/x.log"
rm remote-script/PushHack/x.log

CASE="tag"
git tag -d "v$V" >/dev/null
early "no tag v$V"
git tag v7.8.8
early "no tag v$V"
git commit -q --allow-empty -m later
git tag "v$V" HEAD~1
early "is on another commit"
tag

CASE="bench"
PUSH_HACK_VERSION=$V-bench early "PUSH_HACK_"
PUSH_HACK_RELEASE_KEYS=x early "PUSH_HACK_"
OLD=$V
V=7.8.9-bench
echo $V >VERSION
printf '# Changelog\n\n## [%s] - 2026-12-23\n' $V >CHANGELOG.md
commit
tag
early "bench"
V=$OLD
git reset -q --hard HEAD~1

CASE="no update address"
set_brand UPDATE_URL ""
commit
tag
UPDATE_URL=https://from.the.shell.invalid early "UPDATE_URL"
git reset -q --hard HEAD~1

CASE="changelog"
sed "s/^## .*/## [Unreleased]\n\n## [7x8.9-rc.1]\n\nsee [$V]/" CHANGELOG.md >"$R/b" && cat "$R/b" >CHANGELOG.md
commit
tag
early "CHANGELOG.md has no part [$V]"
git reset -q --hard HEAD~1
tag

CASE="committed program is an old one"
echo x >>hacks/push-catalog/push-catalog
commit
tag
refuses "hacks/push-catalog/push-catalog"
git reset -q --hard HEAD~1

CASE="keys folder: test key, no key"
cp "$TESTKEYS/test-only-release.pub" keys/release.pub
programs
commit
tag
refuses "is for tests only"
git rm -q keys/*.pub
programs
commit
tag
refuses "no keys"

echo "sign_test: ok"
