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
eq "apply is the last thing done" "$(grep -E '^(root|ableton|scp)' "$LOG" | grep -vE 'grep -qi|cat .*guard/off' | tail -n 1)" "$APPLY"
has "push-hack-push-display: active ✓" || fail "status not checked"
has "push-hack-push-manager: inactive" || fail "stub that ended is called active"
has "is new to Push Hack" && fail "known version called new"
cmp "$REPO/hacks/push-display/push_hook.so" "$D/push_hook.so" || fail "hook"
cmp "$REPO/hacks/push-display/known-os" "$D/known-os" || fail "known-os"
[ -x "$D/start-guard" ] && [ -x "$D/guard-watch" ] || fail "guard scripts"
[ -n "$LAYOUT" ] || fail "no layout in releasemeta.json"
eq layouts "$(layouts)" "$LAYOUT $LAYOUT $LAYOUT "
for P in push-manager push-catalog push-display; do
    sh -n "$R/etc/init.d/push-hack-$P" || fail "$P: service script"
    # cut while it is copied: number is gone too
    eq "$P: last line" "$(tail -n 1 "$R/etc/init.d/push-hack-$P")" "# push-hack-layout: $LAYOUT"
done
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
eq "layout only where it was written" "$(layouts)" " $LAYOUT  "

CASE="no catalog address: stops before it touches the Push"
OURS=$REPO
REPO=$R/repo
mkdir "$REPO"
cp -r "$OURS/lib" "$OURS/scripts" "$OURS/hacks" "$OURS/remote-script" "$OURS/releasemeta.json" "$REPO/"
for LINE in 'CATALOG_URL=""' ''; do
    sed "s|^CATALOG_URL=.*|$LINE|" "$OURS/brand.env" >"$REPO/brand.env"
    for HACK in "" "--hack push-catalog" "--dry-run"; do
        export CATALOG_URL=http://from.the.shell.invalid # only brand.env counts
        # shellcheck disable=SC2086
        run scripts/install.sh --yes $HACK && fail "'$LINE' $HACK: exit 0"
        has "No catalog address: CATALOG_URL in brand.env is empty. Nothing was changed." || fail "'$LINE' $HACK: text"
        eq "contact with the Push" "$(cat "$LOG")" ""
    done
    unset CATALOG_URL
    run scripts/install.sh --yes --hack push-display || fail "'$LINE' push-display: exit $?"
done

CASE="layout number missing or damaged: stops before it touches the Push"
cp "$OURS/brand.env" "$REPO/"
for META in '' '{' '{\n  "layout": 0\n}' '{\n  "layout": "x"\n}' '{\n  "layout": 1.5\n}' '{\n  "needs_reinstall": true\n}'; do
    printf "$META" >"$REPO/releasemeta.json"
    for HOW in "" "--repair" "--hack push-display"; do
        # shellcheck disable=SC2086
        run scripts/install.sh --yes $HOW && fail "'$META' $HOW: exit 0"
        has "releasemeta.json has no good layout number. Nothing was changed." || fail "'$META' $HOW: text"
        eq "contact with the Push" "$(cat "$LOG")" ""
    done
done
printf '{\n  "layout": 23,\n  "include_remote_script": true\n}\n' >"$REPO/releasemeta.json"
run scripts/install.sh --yes || fail "23: exit $?"
eq "from releasemeta.json" "$(layouts)" "23 23 23 "
REPO=$OURS
rm -rf "$R/repo"

CASE="which program goes on the Push"
REPO=$R/repo
mkdir -p "$REPO"
cp -r "$OURS/lib" "$OURS/scripts" "$OURS/hacks" "$OURS/remote-script" "$OURS/brand.env" "$OURS/VERSION" "$OURS/releasemeta.json" "$REPO/"
P=$REPO/hacks/push-display
mkdir -p "$P/build"
echo stale >"$P/build/push_hook.so"
touch -d '1 hour ago' "$P/build/push_hook.so"
run scripts/install.sh --yes --hack push-display || fail "exit $?"
cmp "$P/push_hook.so" "$D/push_hook.so" || fail "stale file of build/ installed"
touch "$P/build/push_hook.so" # newer, but nobody asked for a build
run scripts/install.sh --yes --hack push-display || fail "exit $?"
cmp "$P/push_hook.so" "$D/push_hook.so" || fail "file of build/ installed without --build"
touch -d '1 hour ago' "$P/build/push_hook.so" "$P/push_hook.so"
for OUT in push_hook.so build/push_hook.so; do # --build: what make has just made
    printf '#!/bin/sh\necho "new %s" >"$2/%s"\n' "$OUT" "$OUT" >"$R/bin/make"
    chmod +x "$R/bin/make"
    run scripts/install.sh --yes --hack push-display --build || fail "--build: exit $?"
    eq "--build" "$(cat "$D/push_hook.so")" "new $OUT"
    touch -d '1 hour ago' "$P/$OUT"
done
rm "$P/push_hook.so"
run scripts/install.sh --yes --hack push-display || fail "only in build/: exit $?"
eq "only in build/" "$(cat "$D/push_hook.so")" "new build/push_hook.so"
rm "$P/build/push_hook.so"
run scripts/install.sh --yes --hack push-display && fail "no file: exit 0"
has "Run make first" || fail "no file: text"
cp "$OURS/hacks/push-display/push_hook.so" "$P/"

CASE="bench build: only with --bench"
BENCH="is a bench build"
printf 'x\0000.2.2-bench\000y' >"$REPO/hacks/push-manager/push-manager"
for MORE in "" "--hack push-manager" "--dry-run"; do
    # shellcheck disable=SC2086
    run scripts/install.sh --yes $MORE && fail "$MORE: exit 0"
    has "$BENCH" || fail "$MORE: text"
    has "Nothing was changed" || fail "$MORE: text"
    eq "contact with the Push" "$(cat "$LOG")" ""
done
run scripts/install.sh --yes --hack push-manager --bench || fail "--bench: exit $?"
run scripts/install.sh --yes --hack push-catalog || fail "other hack: exit $?"
printf '#!/bin/sh\n' >"$R/bin/make"
export PUSH_HACK_VERSION=0.2.2-bench
run scripts/install.sh --yes --hack push-catalog --build && fail "--build: exit 0"
has "$BENCH" || fail "--build: text"
eq "contact with the Push" "$(cat "$LOG")" ""
run scripts/install.sh --yes --hack push-catalog --build --bench || fail "--build --bench: exit $?"
unset PUSH_HACK_VERSION
rm "$R/bin/make"
REPO=$OURS
rm -rf "$R/repo"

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

# Programs that look like Push3 to the check. Real /proc: name of the file is comm.
mkdir -p "$R/x/push_hook.so" "$R/x/plain"
cp /bin/sleep "$R/x/push_hook.so/Push3" # its path is in maps
cp /bin/sleep "$R/x/plain/Push3"
HOOKED="$R/x/push_hook.so/Push3 60"
PLAIN="$R/x/plain/Push3 60"
ENV="env LD_PRELOAD=/gone/push_hook.so $PLAIN"                 # starts just now
OLD_LAUNCHER="env LD_PRELOAD=/gone/push_hook.so sh $R/push3-launcher.py" # starts the next Push3
NOT_YET="Do not start an AbletonOS update now. Turn your Push off and on with its power button first."
# $1 = name, $2 = other program that runs, rest: uninstall options. Never clean.
not_clean() {
    CASE="uninstall, not clean: $1"
    $2 2>/dev/null & OTHER=$!
    /bin/sleep 0.3
    run scripts/uninstall.sh --yes "${@:3}" && fail "exit 0"
    kill $OTHER; wait $OTHER 2>/dev/null
    has "is clean" && fail "says clean"
    has "Uninstall complete" && fail "says complete"
    has "$NOT_YET" || fail "text"
}
installed() { push 3.23; run scripts/install.sh --yes || fail "install: exit $?"; }
installed; not_clean "hook in Push3" "$HOOKED"
not_clean "second run, still there" "$HOOKED"
CASE="uninstall: again after the power cycle"
$PLAIN & OTHER=$!
run scripts/uninstall.sh --yes || fail "exit $?"
kill $OTHER; wait $OTHER 2>/dev/null
has "Uninstall complete. Push is clean." || fail "text"
installed; not_clean "Push3 just started with it" "$ENV"
installed; not_clean "launcher has it, no Push3 now" "$OLD_LAUNCHER"
installed; not_clean "only push-display" "$HOOKED" --hack push-display
installed; not_clean "purge" "$HOOKED" --purge
not_clean "second run after a purge" "$HOOKED" --purge

CASE="uninstall: pid file is gone, so nothing restarted"
installed
rm "$R/var/lib/push3.pid"
not_clean "no pid file" "$HOOKED"
eq app "$(app)" ""

CASE="uninstall: Push3 cannot be read"
installed
bash -c "$R/x/plain/Push3 0.1 & exec /bin/sleep 60" & OTHER=$! # ended, nobody collects it: maps are empty
/bin/sleep 0.5
run scripts/uninstall.sh --yes && fail "exit 0"
kill $OTHER; wait $OTHER 2>/dev/null
has "is clean" && fail "says clean"
has "cannot check if its screen still runs. $NOT_YET" || fail "text"

CASE="uninstall of one hack: not all is clean"
installed
$HOOKED & OTHER=$!
run scripts/uninstall.sh --yes --hack push-catalog || fail "exit $?"
kill $OTHER; wait $OTHER 2>/dev/null
has "clean" && fail "says clean"
has "push-catalog is removed. The rest of Push Hack stays." || fail "text"

CASE="install after Prepare: says what stays off"
push 3.23
mkdir -p "$D/guard"
echo update >"$D/guard/off"
run scripts/install.sh --yes || fail "exit $?"
eq app "$(app)" "stop start:none "
has "You pressed Prepare for update before, so Push Hack's screen and your hacks are still off. To bring them back, run ./scripts/install.sh --repair." || fail "text"
eq off "$(cat "$D/guard/off")" update
CASE="install after crashes: says it too"
echo crashes >"$D/guard/off"
run scripts/install.sh --yes || fail "exit $?"
has "Live or the Push app stopped several times, so Push Hack's screen stays off. To turn it on, use Try again in Push Manager." || fail "text"
CASE="install, nothing holds the screen off"
rm "$D/guard/off"
run scripts/install.sh --yes || fail "exit $?"
has "off" && fail "says off"

CASE="install drops the record of an old update before Push Manager starts"
U=$R/data/push-hack/update
mkdir -p "$U/staging/files"
echo '{}' >"$U/pending.json"; echo keep >"$U/settings.json"
run scripts/install.sh --yes --dry-run || fail "exit $?"
[ -e "$U/pending.json" ] || fail "dry run: gone"
REST="An unfinished Push Hack update was found. Run ./scripts/install.sh, so that all parts have the same version."
# Before the first new file. Rest: the command
dropped() {
    CASE="record of an old update: $*"
    mkdir -p "$U/staging/files"; echo '{}' >"$U/pending.json"
    echo y | run "$@" || fail "exit $?"
    [ -e "$U/pending.json" ] || [ -e "$U/staging" ] && fail "still there"
    [ -e "$U/settings.json" ] || fail "settings gone"
    [ "$(grep -n 'pending.json' "$LOG" | head -n 1 | cut -d: -f1)" -lt "$(grep -nE '^scp|push-manager start' "$LOG" | head -n 1 | cut -d: -f1)" ] || fail "too late"
}
dropped scripts/install.sh --yes
has "$REST" && fail "full install asks for a full install"
for ONE in push-display push-catalog push-manager; do
    dropped scripts/install.sh --yes --hack $ONE
    has "$REST" || fail "text"
done
dropped hacks/push-display/deploy.sh --no-build
has "$REST" || fail "text"
run scripts/install.sh --yes --hack push-catalog || fail "exit $?"
has "$REST" && fail "no record, but says so"

CASE="no timeout program on the Push: all but the screen"
push 3.23
printf '#!/bin/sh\nexit 127\n' >"$R/bin/timeout"; chmod +x "$R/bin/timeout"
run scripts/install.sh --yes || fail "exit $?"
has "Your Push has no 'timeout' program, so the start check is not safe. Push Hack's screen is off after the next start. Turn your Push off and on with its power button. Before an AbletonOS update, use uninstall.sh." || fail "text"
has "Installation complete" || fail "not complete"
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"
eq app "$(app)" ""
rm "$R/bin/timeout"

CASE="deploy.sh"
push 3.23
echo n | run hacks/push-display/deploy.sh --no-build || fail "no: exit $?"
eq "no: app" "$(app)" ""
eq "no: line" "$(grep -c push_hook "$PUSH3")" 1
echo y | run hacks/push-display/deploy.sh --no-build || fail "yes: exit $?"
eq "yes: app" "$(app)" "stop start:$D/push_hook.so "
eq "layout" "$(layouts)" "  $LAYOUT "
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
