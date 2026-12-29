#!/bin/bash
# Test sign-release.sh in a clone of its own, with keys made here. Needs Rust, make, git, python3.
# With the real minisign: MINISIGN=/path/to/minisign (version 2). Else a stand-in signs.
# Run: make test-scripts
set -uo pipefail
REPO=$(cd "$(dirname "$0")/../.." && pwd)
R=$(cd "$(mktemp -d)" && pwd)
trap 'rm -rf "$R"' EXIT
unset PUSH_HACK_VERSION PUSH_HACK_RELEASE_KEYS PUSH_HACK_UPDATE_URL EXPECT
unset $(git rev-parse --local-env-vars)
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t.invalid
C=$R/repo
CASE=setup
fail() { echo "FAIL: $CASE: $*"; tail -n 30 "$R/out" 2>/dev/null; exit 1; }
has() { grep -qF -- "$1" "$R/out"; }

# --- the clone: our files as they are now, with an address, a key and a changelog ---
mkdir "$C" "$R/bin" "$R/keys" "$R/tmp" "$R/trick"
(cd "$REPO" && git ls-files -coz --exclude-standard -- VERSION LICENSE THIRD-PARTY.txt brand.env CHANGELOG.md releasemeta.json \
    .gitignore Makefile keys lib scripts remote-script hacks/push-manager hacks/push-catalog/{Makefile,hack.json,push-catalog,src} \
    Cargo.toml Cargo.lock rust-toolchain.toml crates hacks/push-catalog/daemon hacks/push-display/{hook,push_hook.so,start-guard,guard-watch,known-os,service.initd,hack.json,src} |
    COPYFILE_DISABLE=1 tar --null -T - -cf -) | tar -xf - -C "$C" || fail copy
TESTKEYS=$C/hacks/push-manager/daemon/src/update/tests/sign
if [ -n "${MINISIGN:-}" ]; then
    ln -s "$MINISIGN" "$R/bin/minisign"
else
    cp "$REPO/scripts/test/minisign_standin.py" "$R/bin/minisign"
fi
cp "$REPO/scripts/test/rust_standin.sh" "$C/scripts/rust-program.sh"
chmod +x "$C/scripts/rust-program.sh"
PATH=$R/bin:$PATH
export MINISIGN_CONFIG_DIR=$R/keys RELEASE_CHECK_TARGET=$R/target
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
# A shell with & at the end starts us deaf to Ctrl-C, and bash cannot undo that
SIGNALS='import os, signal, sys
signal.signal(signal.SIGINT, signal.SIG_DFL)
os.execvp(sys.argv[1], sys.argv[1:])'
# TRICKS: a folder with a program that does something first. The private folder must be gone at every end.
sign() {
    PATH=${TRICKS:+$TRICKS:}$PATH TMPDIR=$R/tmp python3 -Ic "$SIGNALS" bash scripts/sign-release.sh "$@" >"$R/out" 2>&1 </dev/null
    local code=$?
    [ -z "$(ls -A "$R/tmp")" ] || fail "left in the temp folder: $(ls -A "$R/tmp")"
    return $code
}
# trick PROGRAM: stdin is a script that runs before the real one, once
trick() {
    rm -f "$R/trick/"*
    {
        echo '#!/bin/bash'
        printf 'PATH=%q C=%q R=%q\nif [ ! -e "$R/trick/done" ]; then (\ntouch "$R/trick/done"\n' "$PATH" "$C" "$R"
        cat
        printf '); fi\nexec %q "$@"\n' "$(command -v "$1")"
    } >"$R/trick/$1"
    chmod +x "$R/trick/$1"
    TRICKS=$R/trick
}
# dist/ is signed, and has what is in the tag, not what is in the folder now
tagged() {
    [ "$("$R/check" dist "$SHA" "$SIG")" = "$KEY" ] || fail "signature or files are not good"
    tar -xOzf dist/*.tar.gz "$(tar -tzf dist/*.tar.gz | grep '/push-display/known-os$')" | cmp - <(git show "v$V:hacks/push-display/known-os") || fail "archive has a file that is not in the tag"
}
# refuses TEXT [ARGUMENT...]
refuses() {
    sign "${@:2}" && fail "exit 0"
    has "$1" || fail "does not say '$1'"
    [ -z "$(ls dist/*.minisig* dist/*.new 2>/dev/null)" ] || fail "signature left behind"
}
early() { refuses "$@"; has "rust-program.sh" && fail "stops only after the build"; }

git init -q . || fail init
git config gc.auto 0 && git config maintenance.auto false || fail config # git tidies up behind us, a clone then misses files
echo $V >VERSION
set_brand UPDATE_URL https://updates.invalid/list
set_brand REPO somebody/something
printf '# Changelog\n\n## [%s] - 2026-12-23\n\n- x\n' $V >CHANGELOG.md
cp "$R/minisign.pub" keys/release.pub
cp "$R/second.pub" keys/spare.pub
programs
commit
tag
TAGGED=$(git rev-parse HEAD)

CASE="good"
sign || fail "exit $?"
SHA=$(sed -n 's/^Number of this build: //p' "$R/out")
[[ $SHA =~ ^[0-9a-f]{64}$ ]] || fail "number '$SHA'"
[ "$(cd dist && echo *)" = "manifest.json manifest.json.$KEY.minisig $(basename dist/*.tar.gz)" ] || fail "dist/ has $(ls dist)"
[ "$(basename dist/*.tar.gz)" = "$(. ./brand.env && echo "$SLUG")-$V.tar.gz" ] || fail "name of the archive"
[ -z "$(git status --porcelain)" ] || fail "changes the repo: $(git status --porcelain)"
SIG=dist/manifest.json.$KEY.minisig
CARGO_TARGET_DIR=$R/target make -C hacks/push-manager release-check >"$R/out2" 2>&1 && cp hacks/push-manager/build/release-check "$R/check" || fail "release-check"
tagged
[ -z "${MINISIGN:-}" ] || minisign -V -H -p keys/release.pub -m dist/manifest.json -x "$SIG" >"$R/out2" || fail "minisign says no"
has "not compared" || fail "does not say that EXPECT was missing"
sign && has "releases/new" && has "draft" || fail "no next steps"

CASE="release-check"
# not TEXT NUMBER: says no, because of TEXT
not() { "$R/check" "$R/d" "$2" "$SIG" >"$R/out" 2>&1 && fail "passes"; has "$1" || fail "does not say '$1'"; }
again() { rm -rf "$R/d"; cp -R dist "$R/d"; }
again
"$R/check" "$R/d" "$SHA" "$SIG" >/dev/null || fail "copy"
not "number" "${SHA/[0-9]/x}"
sed 's/built_at/built_aT/' dist/manifest.json >"$R/d/manifest.json"
not "is not good" "$SHA"
sed "s/$V/7.8.8/" dist/manifest.json >"$R/d/manifest.json"
not "version" "$SHA"
again
echo >>"$(echo "$R"/d/*.tar.gz)"
not "archive" "$SHA"
# the program in the archive counts, not the one beside it
printf '#!/bin/sh\n' >"$R/trick/make"
chmod +x "$R/trick/make"
cp hacks/push-catalog/push-catalog hacks/push-manager/build/push-manager
OTHER=$(PATH=$R/trick:$PATH bash scripts/package-release.sh | tail -n 1)
again
rm "$R/trick/make"
not "is not in the push-manager" "$OTHER"
sign || fail "exit $?"
tagged

CASE="commit during the build"
trick make <<'END'
cd "$C" && echo 9.99 >>hacks/push-display/known-os && git commit -qam evil
END
sign || fail "exit $?"
[ -e "$R/trick/done" ] || fail "trick did not run"
tagged
git reset -q --hard "v$V"

CASE="file changed and packed again while minisign waits"
trick minisign <<'END'
ls -ld "$PWD/.." >"$R/mode"
cd "$C" && echo 9.99 >>hacks/push-display/known-os && bash scripts/package-release.sh >/dev/null 2>&1
END
EXPECT=$SHA sign || fail "exit $?"
[ -e "$R/trick/done" ] || fail "trick did not run"
tagged
grep -q '^drwx------' "$R/mode" || fail "others can read the private folder: $(cat "$R/mode")"
git reset -q --hard "v$V"

CASE="change that git does not show"
git update-index --skip-worktree hacks/push-display/known-os
echo 9.99 >>hacks/push-display/known-os
touch remote-script/PushHack/x.log # ignored
TRICKS=
sign || fail "exit $?"
tagged
tar -tzf dist/*.tar.gz | grep -q 'x\.log' && fail "ignored file in the archive"
rm remote-script/PushHack/x.log
git update-index --no-skip-worktree hacks/push-display/known-os
git checkout -q .

CASE="files changed in the private folder"
for CHANGE in "sed -i.bak 's/\"layout\": /\"layout\": 9/' dist/manifest.json" \
    'echo >>"$(echo dist/*.tar.gz)"' \
    'echo 9.99 >>hacks/push-display/known-os; bash scripts/package-release.sh >/dev/null 2>&1'; do
    trick minisign <<<"$CHANGE"
    EXPECT=$SHA refuses "changed"
    [ -e "$R/trick/done" ] || fail "trick did not run"
done

CASE="stopped while minisign waits"
for SIGNAL in INT TERM HUP; do
    trick minisign <<<"kill -$SIGNAL \$PPID; sleep 1; exit 1"
    sign && fail "$SIGNAL: exit 0"
    [ -e "$R/trick/done" ] || fail "trick did not run"
    has "Next steps" && fail "$SIGNAL: goes on"
    [ -z "$(ls dist/*.minisig 2>/dev/null)" ] || fail "$SIGNAL: signature left behind"
done
TRICKS=

CASE="Ctrl-C once more while it cleans up"
trick cp <<<"" # makes the folder empty
cat >"$R/trick/cp" <<END
#!/bin/bash
"$(command -v cp)" "\$@" || exit 1
case "\$*" in *.minisig*"$C/dist/") touch "$R/trick/done"; kill -INT \$PPID; sleep 1 ;; esac
END
# The terminal sends it to both: script and rm
cat >"$R/trick/rm" <<END
#!/bin/bash
[ ! -e "$R/trick/done" ] || kill -INT \$PPID \$\$
exec "$(command -v rm)" "\$@"
END
chmod +x "$R/trick/"*
sign && fail "exit 0"
[ -e "$R/trick/done" ] || fail "trick did not run"
[ -z "$(ls dist/*.minisig 2>/dev/null)" ] || fail "signature left behind"
TRICKS=

CASE="git hooks of the user"
mkdir -p "$R/hooks" "$R/template/hooks"
printf '#!/bin/sh\ntouch "%s/hooked"\n[ ! -e hacks/push-display/known-os ] || echo 9.99 >>hacks/push-display/known-os\n' "$R" >"$R/hooks/post-checkout"
chmod +x "$R/hooks/post-checkout"
for HOOK in post-index-change reference-transaction; do cp "$R/hooks/post-checkout" "$R/hooks/$HOOK"; done
cp "$R/hooks/"* "$R/template/hooks/"
for SET in "core.hooksPath $R/hooks" "init.templateDir $R/template"; do
    git config --file "$R/gitconfig" ${SET% *} "${SET#* }"
    GIT_CONFIG_GLOBAL=$R/gitconfig sign || fail "$SET: exit $?"
    tagged
    # git status in our folder may run them, that is not the release
    rm -f "$R/gitconfig" "$R/hooked"
    git checkout -q .
done

CASE="git variables in the environment"
git init -q "$R/elsewhere" || fail init
for DIR in "$C/.git" "$R/elsewhere/.git"; do
    GIT_DIR=$DIR GIT_INDEX_FILE=$R/index GIT_WORK_TREE=$R/elsewhere sign || fail "$DIR: exit $?"
    tagged
    git symbolic-ref -q HEAD >/dev/null || fail "$DIR: HEAD of the repo is detached"
done

CASE="MINISIGN_CONFIG_DIR without the full path"
(cd "$R" && MINISIGN_CONFIG_DIR=keys bash "$C/scripts/sign-release.sh") >"$R/out" 2>&1 </dev/null || fail "exit $?"
tagged
(cd "$R" && MINISIGN_CONFIG_DIR=none bash "$C/scripts/sign-release.sh") >"$R/out" 2>&1 </dev/null && fail "none: exit 0"
has "no private key at $R/none/minisign.key" || fail "none: text"

CASE="layout number"
# release LAYOUT TAG: a commit with this number (or this text), and its tag
layout() {
    printf '%s\n' "$1" | sed 's/^{\(..*\)}$/{+  \1+}/' | tr + '\n' >releasemeta.json # one line each: install.sh reads it so
    programs # it is built in
    git commit -qam "$1" && git tag -f "$2" >/dev/null || fail "commit"
}
layout '{"layout": 3}' v7.8.7
layout '{"needs_reinstall": true}' v7.8.6 # as the old releases
git tag not-a-release
layout '{"layout": 2}' "v$V"
early "layout 2 is smaller than the 3 of v7.8.7"
for BAD in '{}' '{"layout": 0}' '{"layout": "3"}' '{"layout": true}' '{'; do
    layout "$BAD" "v$V"
    early "no good layout number"
done
layout '{"layout": 3}' "v$V"
sign || fail "same number: exit $?"
grep -q '"layout": 3' dist/manifest.json || fail "not in the manifest"
layout '{"layout": 10}' "v$V"
sign || fail "higher number: exit $?"
git tag -d v7.8.7 v7.8.6 not-a-release >/dev/null
git reset -q --hard "$TAGGED"
tag

CASE="EXPECT"
EXPECT=$SHA sign || fail "same number: exit $?"
has "not compared" && fail "says not compared"
EXPECT=${SHA/[0-9]/x} refuses "GitHub has another number"
EXPECT='' early "EXPECT"

CASE="two keys"
sign "$R/keys/minisign.key" "$R/keys/second.key" || fail "exit $?"
[ -s "$SIG" ] && [ -s "dist/manifest.json.$SECOND.minisig" ] || fail "dist/ has $(ls dist)"
(cd "$R/keys" && bash "$C/scripts/sign-release.sh" second.key) >"$R/out" 2>&1 </dev/null || fail "file name without folder: exit $?"
[ "$(cd dist && echo *.minisig)" = "manifest.json.$SECOND.minisig" ] || fail "dist/ has $(ls dist)"

CASE="key is not in the program"
refuses "is not built into this version" "$R/keys/other.key"
refuses "is not built into this version" "$R/keys/minisign.key" "$R/keys/other.key"

CASE="test key"
cp "$TESTKEYS/test-only-release.key" "$R/keys/test.key"
refuses "is not built into this version" "$R/keys/test.key"

CASE="stops early: no old signature stays"
sign || fail "exit $?"
early "no private key" "$R/keys/none.key"
sign || fail "exit $?"
MINISIGN_CONFIG_DIR=$R/none early "no private key"

CASE="private key in the repo"
early "inside the repo" "$TESTKEYS/test-only-release.key"
ln -s "$TESTKEYS/test-only-release.key" "$R/keys/link.key"
early "inside the repo" "$R/keys/link.key"
mkdir -p hacks/push-manager/build
cp "$R/keys/minisign.key" hacks/push-manager/build/minisign.key # ignored
MINISIGN_CONFIG_DIR=$C/hacks/push-manager/build early "inside the repo"
early "hacks/push-manager/build/minisign.key"
mv hacks/push-manager/build/minisign.key dist/my.KEY
early "dist/my.KEY"
rm dist/my.KEY
# crates have public ones: not in what cargo downloaded, also not after a build from the root
for DIR in build hacks/push-manager/build hacks/push-catalog/build hacks/push-display/build; do
    mkdir -p $DIR/cargo/registry/src/crate
    echo public >$DIR/cargo/registry/src/crate/some.gpg.key
done
sign || fail "key in a crate: exit $?"
cp "$R/keys/minisign.key" build/cargo/my.key
early "build/cargo/my.key"
rm -r build hacks/push-manager/build/cargo hacks/push-catalog/build/cargo hacks/push-display/build/cargo
cp "$R/keys/minisign.key" lib/my.key
git add -f lib/my.key
git commit -qm x
early "lib/my.key"
git reset -q --hard HEAD~1

CASE="changes not committed"
echo >>README.md
early "not committed"
rm README.md
echo >>VERSION
early "not committed"
git checkout -q .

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
