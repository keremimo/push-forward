#!/bin/bash
# Test install.sh --repair against a made-up Push. Run: make test-scripts
. "$(dirname "$0")/push_stub.sh"

H=$R/data/push-hack/hacks
G=$D/guard
SHOT() { (cd "$R" && find etc data -type f -exec cksum {} + -o -type l -print -o -type d -print | sort); }
# Steps that matter, in order
steps() {
    grep -oE 'push-hack-push-(manager|catalog) start|catalog -repair|push-display apply' "$LOG" | tr '\n' ',' | sed 's/push-hack-//g'
}
STEPS="push-manager start,push-catalog start,catalog -repair,push-display apply,"
repair() { run scripts/install.sh --repair "$@" </dev/null; }

# After a system update to version $1: /data is there, our files in /etc are not
updated() {
    push "$1"
    mkdir -p "$H/push-manager" "$H/push-catalog" "$G"
    for P in push-manager push-catalog; do
        cp "$REPO/hacks/$P/hack.json" "$H/$P/"
        cat >"$H/$P/$P" <<END
#!/bin/sh
case \$1 in
    -version) echo 0.0.9-other ;;
    -repair)
        echo "catalog -repair" >>"$LOG"
        echo "a: on"
        [ ! -e "$LOG.badhack" ] || { echo "b: could not be turned on"; exit \$(cat "$LOG.badhack"); }
        ;;
    -config) [ ! -e "$G/off" ] || echo "$P sees off" >>"$LOG" ;;
esac
END
        chmod +x "$H/$P/$P"
    done
    echo hook >"$D/push_hook.so"
    cp "$REPO/hacks/push-display/hack.json" "$D/"
}

CASE="known version: all back, no question, one restart"
updated 3.23
repair || fail "exit $?"
has "anyway?" && fail "asked"
eq steps "$(steps)" "$STEPS"
eq app "$(app)" "stop start:$D/push_hook.so "
eq last "$(cat "$G/last")" on
eq "boot links" "$(ls "$R/etc/rc5.d" | tr '\n' ' ')" "S20push-hack-push-catalog S20push-hack-push-display S20push-hack-push-manager "
has "a: on" || fail "lines of push-catalog not shown"
has "Repair complete" || fail "text"
[ -n "$LAYOUT" ] || fail "no layout in releasemeta.json"
eq layouts "$(layouts)" "$LAYOUT $LAYOUT $LAYOUT "

CASE="copies only the guard and the service scripts"
eq scp "$(grep '^scp' "$LOG" | sed "s|.*: $R||; s|\.new\$||" | sort | tr '\n' ' ')" \
    "/data/push-hack/hacks/push-display/guard-watch /data/push-hack/hacks/push-display/known-os /data/push-hack/hacks/push-display/start-guard /etc/init.d/push-hack-push-catalog /etc/init.d/push-hack-push-display /etc/init.d/push-hack-push-manager "
eq "hook as it was" "$(cat "$D/push_hook.so")" hook

CASE="layout number: the update took it away, --repair brings it back"
updated 3.23
eq "after the update" "$(layouts)" "   "
repair || fail "exit $?"
sed -i.bak 's/^# push-hack-layout: .*/# push-hack-layout: 0/' "$R/etc/init.d/push-hack-push-catalog"
rm "$R/etc/init.d/push-hack-push-display"
repair || fail "again: exit $?"
eq "after --repair" "$(layouts)" "$LAYOUT $LAYOUT $LAYOUT "
eq "one line each" "$(cat "$R/etc/init.d/push-hack-push-"{manager,catalog,display} | grep -c push-hack-layout:)" 3

CASE="no timeout program on the Push: all but the screen"
updated 3.23
printf '#!/bin/sh\nexit 127\n' >"$R/bin/timeout"; chmod +x "$R/bin/timeout"
repair || fail "exit $?"
rm "$R/bin/timeout"
has "Your Push has no 'timeout' program, so the start check is not safe. Push Hack's screen is off after the next start. Turn your Push off and on with its power button. Before an AbletonOS update, use uninstall.sh." || fail "text"
has "Repair complete" || fail "not complete"
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"
eq app "$(app)" ""

CASE="record of an old update goes before the new files come"
updated 3.23
U=$R/data/push-hack/update
mkdir -p "$U/staging"; echo '{}' >"$U/pending.json"
repair --dry-run || fail "dry run: exit $?"
[ -e "$U/pending.json" ] || fail "dry run: gone"
repair || fail "exit $?"
[ -e "$U/pending.json" ] || [ -e "$U/staging" ] && fail "still there"
[ "$(grep -n 'pending.json' "$LOG" | head -n 1 | cut -d: -f1)" -lt "$(grep -nE '^scp|push-manager start' "$LOG" | head -n 1 | cut -d: -f1)" ] || fail "too late"
has "An unfinished Push Hack update was found. Run ./scripts/install.sh" || fail "text"

updated 3.23 # as before, for the next case
repair || fail "exit $?"
CASE="core file missing or broken: says so, changes nothing"
broken() { # $1 = name in the text
    SHOT >"$R/before"
    repair && fail "$1: exit 0"
    SHOT >"$R/after"
    cmp "$R/before" "$R/after" || fail "$1: changed something"
    eq "$1: app" "$(app)" ""
    has "$1" || fail "$1: not named"
    has "Run ./scripts/install.sh" || fail "$1: no full install asked"
}
updated 3.23; rm "$H/push-manager/push-manager"; broken push-manager
updated 3.23; printf '\177ELFcut' >"$H/push-catalog/push-catalog"; broken push-catalog
updated 3.23; printf '#!/bin/sh\n' >"$H/push-catalog/push-catalog"; broken push-catalog
updated 3.23; rm "$D/push_hook.so"; broken push_hook.so
updated 3.23; : >"$D/push_hook.so"; broken push_hook.so
updated 3.23; rm "$H/push-manager/hack.json"; broken hack.json
push 3.23; broken push-manager

CASE="new version: asked before anything is changed"
updated 3.99
SHOT >"$R/before"
mkfifo "$R/answer"
: >"$LOG"
bash "$REPO/scripts/install.sh" --repair <"$R/answer" >"$R/out" 2>&1 &
exec 9>"$R/answer"
N=0
until has "AbletonOS 3.99 is new to Push Hack. Turn Push Hack's screen on anyway? [y/N]"; do
    N=$((N + 1)); [ $N -lt 100 ] || fail "no question"; /bin/sleep 0.1
done
SHOT >"$R/after"
cmp "$R/before" "$R/after" || fail "changed something"
echo n >&9
exec 9>&-
wait $! || fail "exit $?"
CASE="new version, answer n"
[ -e "$G/allowed-os" ] && fail "allowed-os written"
eq steps "$(steps)" "$STEPS"
eq app "$(app)" "stop start:none "
has "stays off until you turn it on in Push Manager" || fail "text"

CASE="new version, answer y"
updated 3.99
run scripts/install.sh --repair <<<y || fail "exit $?"
eq allowed-os "$(cat "$G/allowed-os")" 3.99
eq app "$(app)" "stop start:$D/push_hook.so "
CASE="new version, allowed before: no question"
repair || fail "exit $?"
has "anyway?" && fail "asked"

CASE="new version with --yes"
updated 3.99
repair --yes || fail "exit $?"
has "anyway?" && fail "asked"
[ -e "$G/allowed-os" ] && fail "allowed-os written"
has "AbletonOS 3.99 is new to Push Hack" && has "stays off until you turn it on in Push Manager" || fail "text"
eq app "$(app)" "stop start:none "

CASE="version not readable: no question, screen off"
updated 3.23
echo 'NAME=other' >"$R/etc/os-release"
run scripts/install.sh --repair <<<y || fail "exit $?"
has "anyway?" && fail "asked"
[ -e "$G/allowed-os" ] && fail "allowed-os written"
has "The version of AbletonOS cannot be read, so Push Hack's screen stays off." || fail "text"
has "until you turn it on" && fail "Push Manager refuses that"

CASE="off=update is removed, before Push Manager starts"
updated 3.23
echo update >"$G/off"
echo 3 >"$G/starts"
echo hacks >"$G/suspended"
repair || fail "exit $?"
[ -e "$G/off" ] && fail "still there"
[ -e "$G/suspended" ] && fail "page still says that the hacks are off"
grep "sees off" "$LOG" && fail "too late"
eq app "$(app)" "stop start:$D/push_hook.so "

CASE="off=crashes stays, and is said"
updated 3.23
echo crashes >"$G/off"
repair || fail "exit $?"
eq off "$(cat "$G/off")" crashes
eq app "$(app)" "stop start:none "
has "Live or the Push app stopped several times, so Push Hack's screen stays off" || fail "text"

CASE="a hack cannot be turned on: rest goes on, exit not 0"
updated 3.23
echo hacks >"$G/suspended"
echo 1 >"$LOG.badhack"
repair && fail "exit 0"
eq steps "$(steps)" "$STEPS"
eq app "$(app)" "stop start:$D/push_hook.so "
has "b: could not be turned on" || fail "line not shown"
has "Not every hack could be turned on" || fail "text"
has "Repair complete" && fail "says complete"
[ -e "$G/suspended" ] || fail "note is gone, hack is off"
echo 75 >"$LOG.badhack"
repair && fail "busy: exit 0"
has "Push Catalog was busy, so your hacks were not turned on. Run --repair again. All else is repaired." || fail "busy: text"
echo 2 >"$LOG.badhack" # does not know -repair
repair && fail "too old: exit 0"
rm "$LOG.badhack"
has "too old" || fail "too old: text"

CASE="Push app does not start"
updated 3.23
touch "$LOG.nostart"
repair && fail "exit 0"
rm "$LOG.nostart"
has "The Push app does not run" || fail "text"
has "Repair complete" && fail "says complete"
repair && fail "second: exit 0" # not even an old one to restart
has "The Push app does not run" || fail "second: text"
CASE="hacks and Push app both do not run: says both"
for RC in 1 75; do
    updated 3.23
    end_app
    echo $RC >"$LOG.badhack"
    repair && fail "$RC: exit 0"
    has "power button" || fail "$RC: power button"
    has "turned on" && has "Run --repair again." || fail "$RC: hacks"
    rm "$LOG.badhack"
done

CASE="end that nobody planned: exit 1"
updated 3.23
mkdir -p "$R/repo/scripts"
ln -s "$REPO/lib" "$REPO/hacks" "$REPO/remote-script" "$REPO/releasemeta.json" "$R/repo/"
sed 's/^    info "Bringing back your hacks.*/    exit 0/' "$REPO/scripts/install.sh" >"$R/repo/scripts/install.sh"
: >"$LOG"
bash "$R/repo/scripts/install.sh" --repair </dev/null >"$R/out" 2>&1 && fail "exit 0"
has "Service: push-display" || fail "ended too early"
has "Run --repair again. It is safe to repeat." || fail "text"

CASE="connection lost"
AGAIN="Run --repair again. It is safe to repeat."
for CUT in "guard-watch.new' &&" "chmod +x /etc/init.d/push-hack-push-catalog" "-repair" "push-display apply" "push-display status"; do
    updated 3.23
    echo "$CUT" >"$LOG.cut"
    repair && fail "$CUT: exit 0"
    eq "$CUT: last line" "$(tail -n 1 "$R/out" | grep -cF "$AGAIN")" 1
    has "Repair complete" && fail "$CUT: says complete"
    rm "$LOG.cut"
    repair || fail "$CUT: again: exit $?"
    has "$AGAIN" && fail "$CUT: again: text"
    has "Repair complete!" || fail "$CUT: again: not complete"
done

CASE="new SSH key after the update"
updated 3.23
touch "$LOG.newkey"
SHOT >"$R/before"
repair && fail "no answer: exit 0"
SHOT >"$R/after"
cmp "$R/before" "$R/after" || fail "changed something"
[ -e "$LOG.newkey" ] || fail "old key removed without a yes"
has "SSH Key Setup" && fail "wizard"
has "Trust the new key? [y/N]" || fail "not asked"
run scripts/install.sh --repair <<<y || fail "exit $?"
has "SSH Key Setup" && fail "wizard after the yes"
grep -qF "ssh-keygen -R stub.invalid" "$LOG" || fail "old key stays"
has "Repair complete!" || fail "not complete"
rm "$LOG.nokey"

CASE="dry run changes nothing"
updated 3.99
SHOT >"$R/before"
run scripts/install.sh --repair --dry-run <<<y || fail "exit $?"
SHOT >"$R/after"
cmp "$R/before" "$R/after" || fail "changed something"
eq app "$(app)" ""
has "push-hack-push-display apply" || fail "no apply"
has "Repair complete" && fail "says complete"

CASE="not together with --hack or --build"
repair --hack push-manager && fail "--hack: exit 0"
repair --build && fail "--build: exit 0"

end_app
rm -rf "$R"
echo "repair_test: ok"
