#!/bin/bash
# Test install.sh, uninstall.sh and deploy.sh against a made-up Push. Run: make test-guard
. "$(dirname "$0")/../../../scripts/test/push_stub.sh"

CASE="install over the old fixed line: one restart"
push 3.23
sed "s|^    start-stop-daemon|# push-hack: push-display\\nexport LD_PRELOAD=$D/push_hook.so\\n&|" "$R/orig" >"$PUSH3"
run scripts/install.sh --yes || fail "exit $?"
eq app "$(app)" "stop start:$D/push_hook.so "
eq lines "$(grep -c push_hook "$PUSH3")" 1
grep -q 'start-guard 2>/dev/null' "$PUSH3" || fail "no guard line"
eq "apply is the last thing done" "$(grep -E '^(root|ableton|scp)' "$LOG" | grep -v 'grep -qi' | tail -n 1)" "$APPLY"
has "push-hack-push-display: active ✓" || fail "status not checked"
has "push-hack-push-manager: inactive" || fail "stub that ended is called active"
has "is new to Push Hack" && fail "known version called new"
cmp "$REPO/hacks/push-display/push_hook.so" "$D/push_hook.so" || fail "hook"
cmp "$REPO/hacks/push-display/known-os" "$D/known-os" || fail "known-os"
[ -x "$D/start-guard" ] && [ -x "$D/guard-watch" ] || fail "guard scripts"
eq "no leftovers" "$(find "$D" -name '*.new')" ""

CASE="install again: one restart, hook is a new file"
ln "$D/push_hook.so" "$R/mapped" # still open in the Push app
run scripts/install.sh --yes || fail "exit $?"
eq app "$(app)" "stop start:$D/push_hook.so "
eq starts "$(cat "$D/guard/starts")" 1
[ "$D/push_hook.so" -ef "$R/mapped" ] && fail "hook written in place"

CASE="dry run: one apply, nothing done"
run scripts/install.sh --yes --dry-run || fail "exit $?"
eq app "$(app)" ""
grep -q '^scp' "$LOG" && fail "copied"
eq "restarts" "$(grep 'dry-run' "$R/out" | grep -cE 'push-display (stop|start|restart|apply)|init.d/push3')" 1
has "push-hack-push-display apply" || fail "no apply"

CASE="uninstall: one restart, push3 as it was"
run scripts/uninstall.sh --yes || fail "exit $?"
eq app "$(app)" "stop start:none "
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"
eq "planned first" "$(grep -nE 'start-guard. planned|^stop' "$LOG" | head -n 1 | grep -c planned)" 1
[ -e "$D" ] && fail "folder still there"

CASE="only push-display"
push 3.23
run scripts/install.sh --yes --hack push-display || fail "exit $?"
eq app "$(app)" "stop start:$D/push_hook.so "
touch "$PUSH3.push-hack.123" # from a killed run
run scripts/uninstall.sh --yes --hack push-display || fail "uninstall: exit $?"
[ -e "$PUSH3.push-hack.123" ] && fail "copy of push3 stays"
eq "uninstall app" "$(app)" "stop start:none "
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"

CASE="another hack: no restart"
run scripts/install.sh --yes --hack push-catalog || fail "exit $?"
eq app "$(app)" ""

CASE="new AbletonOS: says so before copying, goes on, screen off"
NEW="AbletonOS 3.99 is new to Push Hack. Everything is installed, but Push Hack's screen stays off until you turn it on in Push Manager."
push 3.99
run scripts/install.sh --yes || fail "exit $?"
has "$NEW" || fail "text"
[ "$(grep -nF "$NEW" "$R/out" | cut -d: -f1)" -lt "$(grep -n 'Deploying hack' "$R/out" | head -n 1 | cut -d: -f1)" ] || fail "text too late"
eq app "$(app)" "stop start:none "
eq last "$(cat "$D/guard/last")" version
echo 3.99 >"$D/guard/allowed-os"
run scripts/install.sh --yes || fail "allowed: exit $?"
has "is new to Push Hack" && fail "allowed version called new"
eq "allowed app" "$(app)" "stop start:$D/push_hook.so "

CASE="push3 not understood: install says so, app not touched"
push 3.23
echo 'echo other' >"$PUSH3"
run scripts/install.sh --yes && fail "exit 0"
eq app "$(app)" ""
eq push3 "$(cat "$PUSH3")" "echo other"
has "could not be set up" || fail "text"

CASE="Push app does not start: no success"
push 3.23
touch "$LOG.nostart"
run scripts/install.sh --yes && fail "exit 0"
eq starts "$(app)" "stop start:$D/push_hook.so start:$D/push_hook.so start:$D/push_hook.so "
has "The Push app does not run. Turn your Push off and on with its power button." || fail "text"
has "Installation complete" && fail "says complete"
rm "$LOG.nostart"
"$PUSH3" start >/dev/null 2>&1
touch "$LOG.nostart"
run scripts/uninstall.sh --yes && fail "uninstall: exit 0"
has "Turn your Push off and on with its power button." || fail "uninstall: text"
has "Uninstall complete" && fail "uninstall: says complete"
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"
rm "$LOG.nostart"

CASE="Push app does not run at all: no success"
push 3.23
end_app
run scripts/install.sh --yes && fail "exit 0"
eq app "$(app)" ""
eq line "$(grep -c push_hook "$PUSH3")" 1
has "The Push app does not run. Turn your Push off and on with its power button." || fail "text"

CASE="AbletonOS version not readable"
push 3.23
echo 'NAME=other' >"$R/etc/os-release"
run scripts/install.sh --yes || fail "exit $?"
has "The version of AbletonOS cannot be read, so Push Hack's screen stays off." || fail "text"
has "until you turn it on" && fail "Push Manager refuses that"

CASE="uninstall: lines stay in push3"
push 3.23
run scripts/install.sh --yes || fail "exit $?"
cp "$PUSH3" "$R/good"
echo 'if then' >>"$PUSH3"
run scripts/uninstall.sh --yes --purge && fail "exit 0"
has "Push is clean" && fail "says clean"
has "ERROR: new" || fail "error of stop hidden"
has "deploy.sh --remove" || fail "does not say what to do"
[ -d "$R/data/push-hack" ] || fail "purged: second run would find nothing"
cp "$R/good" "$PUSH3"
run hacks/push-display/deploy.sh --remove || fail "remove: exit $?"
run scripts/uninstall.sh --yes --purge || fail "second: exit $?"
has "Push is clean" || fail "second: text"
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"

CASE="deploy.sh"
push 3.23
echo n | run hacks/push-display/deploy.sh --no-build || fail "no: exit $?"
eq "no: app" "$(app)" ""
eq "no: line" "$(grep -c push_hook "$PUSH3")" 1
echo y | run hacks/push-display/deploy.sh --no-build || fail "yes: exit $?"
eq "yes: app" "$(app)" "stop start:$D/push_hook.so "
[ -e "$R/etc/rc5.d/S20push-hack-push-display" ] || fail "no boot link"
touch "$PUSH3.push-hack.123"
run hacks/push-display/deploy.sh --remove || fail "remove: exit $?"
[ -e "$PUSH3.push-hack.123" ] && fail "copy of push3 stays"
ls "$R/etc/rc5.d/"*push-display 2>/dev/null && fail "boot link stays"
eq "remove: app" "$(app)" "stop start:none "
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"

# $1 = name, rest: command. Must stop at the changed key.
stops() {
    CASE="changed SSH key: $1"; shift
    "$@" && fail "exit 0"
    grep -q ssh-keygen "$LOG" && fail "known keys changed"
    [ -e "$LOG.newkey" ] || fail "old key gone"
    has "has another SSH key" || fail "not explained"
    eq "commands after it" "$(grep -c '^\(root\|scp\)' "$LOG")" 0
    eq app "$(app)" ""
}
# Same, but the user says yes
goes_on() {
    CASE="changed SSH key, yes: $1"; shift
    touch "$LOG.newkey"
    "$@"
    grep -qF "ssh-keygen -R stub.invalid" "$LOG" || fail "old key stays"
    has "Trust the new key? [y/N]" || fail "not asked"
    rm "$LOG.nokey"
}
push 3.23
touch "$LOG.newkey"
stops "install --yes" run scripts/install.sh --yes <<<y
has "Run it once without --yes" || fail "text"
stops "install --dry-run" run scripts/install.sh --yes --dry-run <<<y
has "without --dry-run" || fail "text"
stops "repair --yes" run scripts/install.sh --repair --yes <<<y
has "Run it once without --yes" || fail "text"
stops "repair --dry-run" run scripts/install.sh --repair --dry-run <<<y
has "without --dry-run" || fail "text"
stops "uninstall, no" run scripts/uninstall.sh <<<n
stops "uninstall --yes" run scripts/uninstall.sh --yes <<<y
has "Run it once without --yes" || fail "text"
stops "deploy, no" run hacks/push-display/deploy.sh --no-build <<<n
stops "deploy --remove, no" run hacks/push-display/deploy.sh --remove <<<n
stops "discover, no" run scripts/discover.sh <<<n

goes_on deploy run hacks/push-display/deploy.sh --no-build <<<$'y\ny'
eq app "$(app)" "stop start:$D/push_hook.so "
goes_on uninstall run scripts/uninstall.sh <<<$'y\ny'
has "Push is clean" || fail "not done"
goes_on discover run scripts/discover.sh <<<y
has "Connected to" || fail "not connected"

CASE="old key cannot be removed: stop"
touch "$LOG.newkey" "$LOG.keepkey"
run scripts/uninstall.sh <<<$'y\ny' && fail "exit 0"
has "still knows the old key" || fail "text"
rm "$LOG.newkey" "$LOG.keepkey"

CASE="Push never seen before: no question"
touch "$LOG.nokey"
for S in "scripts/install.sh --yes" "scripts/discover.sh" "scripts/uninstall.sh --yes"; do
    run $S </dev/null
    has "Connected to" || fail "$S: not connected"
    has "SSH key" && fail "$S: asked"
done
rm "$LOG.nokey"

end_app
rm -rf "$R"
echo "install_test: ok"
