#!/bin/bash
# Test lib/links-out.sh and lib/originals-out.sh with uninstall.sh against a made-up Push. Run: make test-scripts
. "$(dirname "$0")/push_stub.sh"
V="$R/data/.vst3" L="$R/data/.vst3-linked" X="Surge XT.vst3"
SO="Contents/x86_64-linux/Surge XT.so"
# Hash of this bundle as Push Manager writes it: same one in daemon/src/plugins/store/tests/links.rs
HASH=34cf47ffec763b25253cc5cea5afaf2d9ab0ab92d63976490f700b348d8eae34

plugin() { mkdir -p "$1/Contents/x86_64-linux"; echo "$2" >"$1/$SO"; }
ours() {
    mkdir -p "$1/Contents/x86_64-linux" "$1/Contents/Resources"
    printf 'ours 1' >"$1/$SO"
    printf device >"$1/Contents/Resources/livedevice.json"
    printf '/data/.vst3-linked/%s\n/tmp/push-link/1\n%s\n' "$X/$SO" "$HASH" >"$1/Contents/x86_64-linux/link.txt"
}
linked() {
    push 3.23
    run scripts/install.sh --yes || fail "install: exit $?"
    ours "$V/$X"
    plugin "$L/$X" real
}
real_is_back() { eq "in .vst3" "$(cat "$V/$X/$SO")" real; [ ! -e "$V/$X/Contents/x86_64-linux/link.txt" ] || fail "link.txt"; }

CASE="uninstall: the plugin comes back, while Live is stopped"
linked
ours "$L/$X.new"
plugin "$V/Other.vst3" other
run scripts/uninstall.sh --yes || fail "exit $?"
real_is_back
[ ! -e "$L" ] || fail ".vst3-linked is left: $(ls "$L")"
eq other "$(cat "$V/Other.vst3/$SO")" other
eq "stops of Live" "$(app | grep -o stop | wc -l | tr -d ' ')" 2 # ours, and the one of push-display
has "Push is clean" || fail "text"

CASE="uninstall --purge"
linked
run scripts/uninstall.sh --yes --purge || fail "exit $?"
real_is_back

CASE="only another hack: the link stays"
linked
run scripts/uninstall.sh --yes --hack push-catalog || fail "exit $?"
eq "in .vst3" "$(cat "$V/$X/$SO")" "ours 1"

CASE="cut between the two moves, then again"
linked
mv "$V/$X" "$L/$X.out"
run scripts/uninstall.sh --yes || fail "exit $?"
real_is_back
[ ! -e "$L" ] || fail ".vst3-linked is left"

CASE="switch is on, Live was not restarted yet: no stop for it"
push 3.23
run scripts/install.sh --yes || fail "install: exit $?"
plugin "$V/$X" real
ours "$L/$X"
run scripts/uninstall.sh --yes || fail "exit $?"
real_is_back
[ ! -e "$L" ] || fail ".vst3-linked is left"
eq "stops of Live" "$(app | grep -o stop | wc -l | tr -d ' ')" 1

CASE="the user copied a new version over ours: both stay"
linked
echo newer >"$V/$X/$SO"
run scripts/uninstall.sh --yes || fail "exit $?"
eq "in .vst3" "$(cat "$V/$X/$SO")" newer
eq "older one" "$(cat "$L/$X/$SO")" real
has "$X: you put another version in its place" || fail "text"

CASE="Live is asked to end first, before the script of Ableton kills it"
linked
bash -c 'exec -a /opt/push3/Live /bin/sleep 60' & OTHER=$!
run scripts/uninstall.sh --yes || fail "exit $?"
wait $OTHER 2>/dev/null; eq "how Live ended" $? 143 # TERM
real_is_back

CASE="Live does not stop: nothing moves, nothing is removed"
linked
bash -c 'trap "" TERM; exec -a /opt/push3/Live /bin/sleep 60' & OTHER=$!
run scripts/uninstall.sh --yes --purge && fail "exit 0"
kill -9 $OTHER; wait $OTHER 2>/dev/null
eq "in .vst3" "$(cat "$V/$X/$SO")" "ours 1"
eq "real one" "$(cat "$L/$X/$SO")" real
[ -d "$R/data/push-hack" ] || fail "removed"

# What Push Manager makes for Windows, and what looks like it
windows() {
    push 3.23
    run scripts/install.sh --yes || fail "install: exit $?"
    mkdir -p "$V/Win.vst3/Contents/x86_64-win" "$V/Hand.vst3/Contents/x86_64-win" "$R/data/.local/share"
    : >"$V/Win.vst3/Contents/push-hack-windows"
    SUM=$(: | sha256sum | cut -d' ' -f1)
    SUM=$(printf '26 Contents/push-hack-windows %s\n' "$SUM" | sha256sum | cut -d' ' -f1)
    mkdir -p "$R/data/push-hack/plugins"
    printf '{"plugins": [{"bundles": {\n  "%s": "%s"\n}}]}\n' "$V/Win.vst3" "$SUM" >"$R/data/push-hack/plugins/state.json"
    plugin "$V/$X" real
    ln -s "$1" "$R/data/.local/share/yabridge"
}
Y="$R/data/.local/share/yabridge"

CASE="uninstall: Windows plugins stay"
windows "$R/data/push-hack/windows-plugins/runtime/yabridge"
run scripts/uninstall.sh --yes || fail "exit $?"
[ -e "$V/Win.vst3" ] && [ -L "$Y" ] || fail "removed"
eq "stops of Live" "$(app | grep -o stop | wc -l | tr -d ' ')" 1

CASE="uninstall --hack push-manager --purge: Windows plugins stay, push-hack does too"
windows "$R/data/push-hack/windows-plugins/runtime/yabridge"
run scripts/uninstall.sh --yes --hack push-manager --purge || fail "exit $?"
[ -e "$V/Win.vst3" ] && [ -L "$Y" ] || fail "removed"

CASE="uninstall --purge: only ours of them go, while Live is stopped"
windows "$R/data/push-hack/windows-plugins/runtime/yabridge"
run scripts/uninstall.sh --yes --purge || fail "exit $?"
[ ! -e "$V/Win.vst3" ] && [ ! -L "$Y" ] || fail "still there"
[ -d "$V/Hand.vst3" ] || fail "the user's own is gone"
eq "in .vst3" "$(cat "$V/$X/$SO")" real
eq "stops of Live" "$(app | grep -o stop | wc -l | tr -d ' ')" 2

CASE="uninstall --purge: one behind our link goes too"
windows "$R/data/push-hack/windows-plugins/runtime/yabridge"
mkdir -p "$L"
mv "$V/Win.vst3" "$L/"
mkdir -p "$V/Win.vst3/Contents/x86_64-linux"
: >"$V/Win.vst3/Contents/push-hack-windows"
printf '%s\n/tmp/push-link/1\n%s\n' "/data/.vst3-linked/Win.vst3/Contents/x86_64-linux/Win.so" "$SUM" \
    >"$V/Win.vst3/Contents/x86_64-linux/link.txt"
run scripts/uninstall.sh --yes --purge || fail "exit $?"
[ ! -e "$V/Win.vst3" ] && [ ! -e "$L" ] || fail "still there"
! has "was changed" || fail "text"

CASE="uninstall --purge: a Windows plugin that the user changed stays"
windows "$R/data/push-hack/windows-plugins/runtime/yabridge"
echo mine >"$V/Win.vst3/Contents/x86_64-win/license"
run scripts/uninstall.sh --yes --purge || fail "exit $?"
[ -f "$V/Win.vst3/Contents/x86_64-win/license" ] && [ ! -L "$Y" ] || fail "gone, or link is there"
has "Win.vst3: this Windows plugin was changed, so it stays" || fail "text"
eq "stops of Live" "$(app | grep -o stop | wc -l | tr -d ' ')" 1

CASE="uninstall --purge: a link of the user to another yabridge stays"
windows "$R/data/my-yabridge"
rm -rf "$V/Win.vst3"
run scripts/uninstall.sh --yes --purge || fail "exit $?"
[ -L "$Y" ] || fail "link is gone"
eq "stops of Live" "$(app | grep -o stop | wc -l | tr -d ' ')" 1

# lib/originals-out.sh
CASE="uninstall --purge: preset files in folders of plugins go, only ours"
push 3.23
run scripts/install.sh --yes || fail "install: exit $?"
VITAL="$R/data/.local/share/vital" SURGE="$R/data/.local/share/surge-xt" PATCHES="$R/data/Documents/Surge XT/Patches"
LIST=
file() { # <path> <what is in it now>: listed with the hash of "ours"
    mkdir -p "${1%/*}"
    printf %s "$2" >"$1"
    LIST=$LIST,$(printf '"%s":"%s"' "$(printf %s "$1" | sed 's/[\\"]/\\&/g')" "$(printf ours | sha256sum | cut -d' ' -f1)")
}
file "$VITAL/Mine/Presets/Bass/Örnek \"1\" \\ {a}, b.vital" ours
file "$VITAL/Other/Presets/Changed.vital" changed
file "$PATCHES/Set/One.fxp" ours
file "$SURGE/patches_factory/Pads/Two.fxp" ours
file "$R/data/elsewhere/Three.vital" ours
file "$VITAL/../vital/Four.vital" ours
mkdir -p "$R/data/away" && ln -s "$R/data/away" "$VITAL/Linked"
file "$VITAL/Linked/Five.vital" ours
echo mine >"$VITAL/Mine/user.vital"
mkdir -p "$R/data/push-hack/plugins"
printf '{"sets":[{"away":false,"files":{%s},"pack":"Mine","plugin":"Vital","with":true}],"version":1}' "${LIST#,}" >"$R/data/push-hack/plugins/originals.json"
run scripts/uninstall.sh --yes --purge || fail "exit $?"
[ ! -e "$VITAL/Mine/Presets" ] && [ ! -e "$PATCHES/Set" ] && [ ! -e "$SURGE" ] || fail "still there"
[ -d "$PATCHES" ] && [ -e "$VITAL/Mine/user.vital" ] && [ -e "$VITAL/Other/Presets/Changed.vital" ] || fail "the user's is gone"
[ -e "$R/data/elsewhere/Three.vital" ] && [ -e "$VITAL/Four.vital" ] && [ -e "$R/data/away/Five.vital" ] || fail "outside our folders, or through a link"
has "that you changed: 1. They stay" || fail "text"
[ ! -e "$R/data/push-hack" ] || fail "push-hack is left"

CASE="uninstall without --purge: they stay"
push 3.23
run scripts/install.sh --yes || fail "install: exit $?"
LIST=
file "$VITAL/Mine/One.vital" ours
mkdir -p "$R/data/push-hack/plugins"
printf '{"sets":[{"files":{%s}}],"version":1}' "${LIST#,}" >"$R/data/push-hack/plugins/originals.json"
run scripts/uninstall.sh --yes || fail "exit $?"
[ -e "$VITAL/Mine/One.vital" ] || fail "gone"

end_app
rm -rf "$R"
echo "links_test: ok"
