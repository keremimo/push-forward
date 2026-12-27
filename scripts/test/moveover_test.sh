#!/bin/bash
# From the original Push Hack to ours and back, with the real scripts of both against a made-up Push.
# Run: bash scripts/test/moveover_test.sh (git, Docker; half a minute)
# The original: v0.2.1-alpha, by its number, so that the tag is not needed.
ORIGINAL=83c1f3eb7221bb04636e6ebbbf3128006c6d1f83
if [ "${1:-}" != inside ]; then
    set -euo pipefail
    cd "$(dirname "$0")/../.."
    git cat-file -e "$ORIGINAL^{commit}" || { echo "FAIL: this clone has not the whole history"; exit 1; }
    T=$(mktemp -d)
    trap 'rm -rf "$T"' EXIT
    # shellcheck disable=SC2046
    COPYFILE_DISABLE=1 tar -cf - $(git ls-files -c lib scripts remote-script brand.env releasemeta.json VERSION hacks/*/hack.json \
        hacks/push-display hacks/push-manager/push-manager hacks/push-catalog/push-catalog) scripts/test/moveover_test.sh | tar -xf - -C "$T"
    mkdir "$T/original"
    git archive "$ORIGINAL" lib scripts remote-script releasemeta.json VERSION hacks | tar -xf - -C "$T/original"
    sh scripts/box.sh debian:bookworm-slim /repo "$T" "installer original" "--network none" bash /repo/scripts/test/moveover_test.sh inside
    exit
fi

. "$(dirname "$0")/push_stub.sh"
OURS=$REPO THEIRS=$REPO/original
H=$R/data/push-hack
SCRIPT="$R/data/Music/Ableton/User Library/Remote Scripts/PushHack"

# What Push Manager says to install.sh. The original's ends with 2 for -product
as_ours() {
    REPO=$OURS
    printf '#!/bin/sh\ncase $1 in -product) echo "%s" ;; -version) echo 9.9.9 ;; esac\n' "$NAME" >"$R/program"
}
as_theirs() {
    REPO=$THEIRS
    printf '#!/bin/sh\ncase $1 in -product) exit 2 ;; -version) echo 0.2.1-alpha ;; esac\n' >"$R/program"
}
ours() { as_ours; run "$@"; }
theirs() { as_theirs; run "$@"; }

# Of the user, and of other hacks. Must live through every install
users_files() {
    (cd "$R/data" && find push-hack/hacks/demo push-hack/data push-hack/plugins push-hack/enabled-hacks push-hack/update/state.json \
        .vst3 -type f -exec sha256sum {} + | sort -k 2; cat "$R/etc/init.d/push-hack-demo")
}
fill() {
    mkdir -p "$H/hacks/demo/files" "$H/data/demo" "$H/plugins/replaced/Mine.vst3" "$H/update" "$R/data/.vst3/Synth.vst3"
    echo '{"id":"demo","port":7711}' >"$H/hacks/demo/hack.json"
    echo own >"$H/hacks/demo/files/preset"
    echo set >"$H/data/demo/state"
    echo mine >"$H/plugins/replaced/Mine.vst3/x"
    echo '{"plugins":[]}' >"$H/plugins/installed.json"
    echo demo >"$H/enabled-hacks"
    echo '{"latest":"0.2.2"}' >"$H/update/state.json"
    echo synth >"$R/data/.vst3/Synth.vst3/x"
    printf '#!/bin/sh\n[ "$1" != status ] || echo running\n' >"$R/etc/init.d/push-hack-demo"
    chmod 755 "$R/etc/init.d/push-hack-demo"
    users_files >"$R/before"
}
# After an install: one line of one of us, the files of the user, and whose service runs
installed() { # ours | theirs
    local from=$OURS
    [ "$1" = ours ] || from=$THEIRS
    sh -n "$PUSH3" || fail "push3 is broken"
    eq "lines with the hook in push3" "$(grep -c '^[^#].*LD_PRELOAD' "$PUSH3")" 1
    eq "marks in push3" "$(grep -c '^# push-hack: push-display$' "$PUSH3")" 1
    case $1 in
        ours) grep -q 'start-guard' "$PUSH3" || fail "not our line in push3"; eq layouts "$(layouts)" "$LAYOUT $LAYOUT $LAYOUT " ;;
        theirs) grep -q 'start-guard' "$PUSH3" && fail "our line is still in push3"; eq layouts "$(layouts)" "   " ;;
    esac
    # without our line it is Ableton's
    sed -e '/^# push-hack: push-display$/d' -e '/LD_PRELOAD.*push_hook/d' "$PUSH3" | cmp - "$R/orig" || fail "more is changed in push3"
    diff -r -x __pycache__ "$from/remote-script/PushHack" "$SCRIPT" >&2 || fail "Remote Script of the other one"
    cmp -s "$from/hacks/push-display/push_hook.so" "$D/push_hook.so" || fail "hook of the other one"
    users_files >"$R/after"
    diff "$R/before" "$R/after" || fail "files of the user"
}
clean() {
    cmp "$PUSH3" "$R/orig" || fail "push3 is not Ableton's"
    ls "$R/etc/init.d" | grep '^push-hack-' && fail "a service is left"
    [ ! -e "$R/data/push-hack/plugins/replaced/Mine.vst3/x" ] && fail "plugin of the user is gone"
    [ -e "$R/data/.vst3/Synth.vst3/x" ] || fail "plugin is gone"
}
# install.sh without --yes, answers typed: it wants a terminal
typed() { # <answers>
    as_ours
    : >"$LOG"
    printf "$1" | script -qec "bash '$REPO/scripts/install.sh'" /dev/null >"$R/out" 2>&1
}
FOUND_THEIRS="Found on your Push: Push Hack by Federico Pepe 0.2.1-alpha"

CASE="first install: nothing found"
push 3.23
fill
ours scripts/install.sh --yes || fail "exit $?"
has "Found on your Push" && fail "found something"
installed ours

CASE="ours again: says what it found"
ours scripts/install.sh --yes || fail "exit $?"
has "Found on your Push: $NAME 9.9.9" || fail "text"
installed ours

CASE="ours to the original"
theirs scripts/install.sh --yes || fail "exit $?"
installed theirs

CASE="the original to ours: answer n"
cp -r "$R/etc" "$R/etc.before"
typed 'Yes\nn\n' && fail "went on"
has "$FOUND_THEIRS" || fail "text"
has "Your add-ons, plugins and files stay. Its programs are replaced." && has "Go on? [y/N]" || fail "question"
has "Nothing was changed." || fail "end"
diff -r "$R/etc" "$R/etc.before" || fail "changed something"
eq app "$(app)" ""
installed theirs

CASE="the original to ours: answer y"
typed 'Yes\ny\n' || fail "exit $?"
installed ours

CASE="back to the original, and to ours with --yes"
theirs scripts/install.sh --yes || fail "exit $?"
installed theirs
ours scripts/install.sh --yes --dry-run || fail "dry run: exit $?"
has "$FOUND_THEIRS" || fail "dry run: text"
installed theirs
ours scripts/install.sh --yes || fail "exit $?"
has "$FOUND_THEIRS" || fail "text"
has "Go on?" && fail "asked"
installed ours

CASE="our uninstall"
ours scripts/uninstall.sh --yes || fail "exit $?"
clean

CASE="our uninstall over the original"
push 3.23
fill
theirs scripts/install.sh --yes || fail "install: exit $?"
installed theirs
ours scripts/uninstall.sh --yes || fail "exit $?"
clean

CASE="the original's uninstall over ours, then ours again"
push 3.23
fill
ours scripts/install.sh --yes || fail "install: exit $?"
theirs scripts/uninstall.sh --yes || fail "exit $?"
clean
fill
ours scripts/install.sh --yes || fail "install: exit $?"
installed ours
ours scripts/uninstall.sh --yes || fail "exit $?"
clean

end_app
echo "moveover_test: ok"
