#!/bin/sh
# Test service.initd on a copy of the real push3 script. Run: make test-guard
SRC=$(cd "$(dirname "$0")/.." && pwd)
TMP=$(mktemp -d)
export LOG="$TMP/log" PUSH3_INITD="$TMP/push3" PUSH3_PIDFILE="$TMP/push3.pid"
export GUARD_DIR="$TMP/hack" GUARD_PIDFILE="$PUSH3_PIDFILE" GUARD_OS_RELEASE="$TMP/os-release"
unset RUNLEVEL LD_PRELOAD
HOOK=$TMP/hack/push_hook.so
MARKER='# push-hack: push-display'

# --- helpers ---

fail() { echo "FAIL: $CASE: $*"; end_app; exit 1; }

eq() { [ "$2" = "$3" ] || fail "$1: want '$3', got '$2'"; }

log() { tr '\n' ' ' <"$LOG"; }

running() {
    [ -s "$PUSH3_PIDFILE" ] && [ -n "$(tr '\0' ' ' 2>/dev/null <"/proc/$(cat "$PUSH3_PIDFILE")/cmdline")" ]
}

# All launchers we ever started, pid file or not
end_app() {
    [ -e "$LOG.pids" ] && kill -9 $(cat "$LOG.pids") 2>/dev/null
    rm -f "$PUSH3_PIDFILE" "$LOG.pids"
    # A stub Live of the case before must not be the Live of the next one
    for I in 1 2 3 4 5 6 7 8 9 10; do
        grep -qs '^/opt/push3/Live' /proc/[0-9]*/cmdline || break
        sleep 0.2
    done
}

start_app() { "$PUSH3_INITD" start >/dev/null 2>&1; running || fail "stub app does not run"; : >"$LOG"; }

svc() { sh "$TMP/service" "$@" >"$TMP/out" 2>&1; }

lines() { grep -c "$1" "$PUSH3_INITD"; }

same() { cmp -s "$TMP/orig" "$PUSH3_INITD" || fail "push3 is not the original"; }

# Line as old service made it: fixed, no guard
old_patch() {
    sed "s|^    start-stop-daemon|$MARKER\\
export LD_PRELOAD=$HOOK\\
&|" "$TMP/orig" >"$PUSH3_INITD"
    [ "$(lines 'export LD_PRELOAD')" = 1 ] || fail "old patch not made"
}

guard() { cat >"$TMP/hack/start-guard"; }

new() {
    CASE=$1
    end_app
    rm -rf "$TMP/hack" "$TMP/logs"
    mkdir -p "$TMP/hack"
    cp "$TMP/orig" "$PUSH3_INITD"
    chmod 754 "$PUSH3_INITD"
    rm -f "$LOG.live" "$LOG.asks"
    : >"$HOOK"
    : >"$LOG"
    guard <<END
[ "\$1" = planned ] && { echo planned >>"$LOG"; exit 0; }
echo $HOOK
END
}

# --- stubs: only launcher start, pid file and ps are not real ---

mkdir "$TMP/bin"
PATH=$TMP/bin:$PATH
# Real names, /opt/push3 is a tmpfs. docker-init: small program that run its argument.
cp /sbin/docker-init /opt/push3/XPython3Exe || exit 1
# $LOG.live: the launcher has a Live below it, and brings a new one when it ends, as the real one.
# "--" after Live: docker-init of a Linux computer (glibc) reads the stub's own options as its own
# and never starts it. The one of Docker on a Mac does not: the test passed there and failed on GitHub
cat >/opt/push3/push3-launcher.pyc <<'END'
#!/bin/sh
[ -e "$LOG.live" ] || exec sleep 60
echo $$ >>"$LOG.pids"
while kill -0 $PPID 2>/dev/null; do
    /opt/push3/Live -- /opt/push3/live-stub --crashpad-fd 5 &
    wait $!
    sleep 0.3
done
END
# Live: quits when asked. $LOG.asks: it has a Set with changes, asks on the Push and stays
cp /sbin/docker-init /opt/push3/Live || exit 1
cat >/opt/push3/live-stub <<'END'
#!/bin/sh
echo $$ >>"$LOG.pids"
if [ -e "$LOG.asks" ]; then
    trap 'echo live:asks >>"$LOG"' TERM
else
    trap 'echo live:quit >>"$LOG"; exit 0' TERM
fi
: >"$LOG.up" # trap stands
while :; do sleep 0.1; done
END
chmod +x /opt/push3/*
cat >"$TMP/bin/start-stop-daemon" <<'END'
#!/bin/sh
echo "start:${LD_PRELOAD:-none}" >>"$LOG"
unset LD_PRELOAD
[ -e "$LOG.nostart" ] && { rm "$LOG.nostart"; exit 1; }
[ -e "$LOG.neverstart" ] && exit 1
/opt/push3/XPython3Exe /opt/push3/push3-launcher.pyc </dev/null >/dev/null 2>&1 &
echo $! >>"$LOG.pids"
[ -e "$LOG.nopid" ] || echo $! >"$PUSH3_PIDFILE"
END
# push3 stop asks ps for children
printf '#!/bin/sh\necho stop >>"$LOG"\n' >"$TMP/bin/ps"
chmod +x "$TMP/bin/"*
sed "s|^PIDFILE=.*|PIDFILE=$PUSH3_PIDFILE|" "$SRC/test/push3.initd" >"$TMP/orig"
render() {
    sed -e "s|{{HACK_ID}}|push-display|g" -e "s|{{SVC_NAME}}|push-hack-push-display|g" \
        -e "s|{{HACK_DIR}}|$1|g" -e "s|{{LOG_DIR}}|$TMP/logs|g" \
        -e 's/sleep 2$/sleep 0.5/; s/sleep 1$/sleep 0.2/' "$SRC/service.initd"
}
render "$TMP/hack" >"$TMP/service"
ONCE="planned stop start:$HOOK "

# Number of a stub Live, when it is there
live_pid() {
    for D in /proc/[0-9]*; do
        case $(tr '\0' ' ' 2>/dev/null <"$D/cmdline") in
            "/opt/push3/Live "*) echo "${D#/proc/}"; return 0 ;;
        esac
    done
    return 1
}

# App with a Live below the launcher. Sets OLD.
start_live() {
    : >"$LOG.live"
    rm -f "$LOG.up"
    start_app
    # Wait for its word, not a guessed time: busy computer needs seconds to start four programs
    I=0
    while [ ! -e "$LOG.up" ] && [ $I -lt 200 ]; do
        sleep 0.1
        I=$((I + 1))
    done
    OLD=$(live_pid) || fail "stub Live does not run"
}

# --- the line ---

new "exact lines, before start"
render /data/push-hack/hacks/push-display >"$TMP/real"
sh "$TMP/real" patch >"$TMP/out" 2>&1 || fail "patch: $(cat "$TMP/out")"
cat >"$TMP/want" <<'END'
# push-hack: push-display
H=$(timeout 3 sh /data/push-hack/hacks/push-display/start-guard 2>/dev/null) || H=; [ "$H" = /data/push-hack/hacks/push-display/push_hook.so ] && [ -r "$H" ] && export LD_PRELOAD="$H" # push_hook
    start-stop-daemon -b --pidfile $PIDFILE -c ableton -m -S -- $PYTHON /opt/push3/push3-launcher.py*
END
grep -A2 -F "$MARKER" "$PUSH3_INITD" >"$TMP/got"
cmp "$TMP/want" "$TMP/got" || fail "$(cat "$TMP/got")"

new "patch twice gives one line"
svc patch || fail "exit $?"
cp "$PUSH3_INITD" "$TMP/once"
INODE=$(ls -i "$PUSH3_INITD")
svc patch || fail "second: exit $?"
eq marker "$(lines "$MARKER")" 1
eq line "$(lines 'export LD_PRELOAD')" 1
cmp -s "$TMP/once" "$PUSH3_INITD" || fail "second patch changed the file"
eq "file not written again" "$(ls -i "$PUSH3_INITD")" "$INODE"
eq "mode kept" "$(ls -l "$PUSH3_INITD" | cut -c1-10)" "-rwxr-xr--"
eq "nothing started" "$(log)" ""
eq "no leftovers" "$(ls "$TMP" | grep 'push3\.' | tr '\n' ' ')" ""

new "old fixed line is replaced"
old_patch
svc patch || fail "exit $?"
cmp -s "$TMP/once" "$PUSH3_INITD" || fail "not the same as a fresh patch"

new "patched file passes sh -n"
svc patch
sh -n "$PUSH3_INITD" || fail "sh -n"

mkdir "$TMP/notimeout"
printf '#!/bin/sh\nexit 127\n' >"$TMP/notimeout/timeout"
chmod +x "$TMP/notimeout/timeout"
for DO in patch start apply restart; do
    new "no timeout program, $DO: no line, says why, no restart"
    start_app
    PATH=$TMP/notimeout:$PATH svc $DO
    eq exit $? 5
    same
    grep -q "no 'timeout' program.*screen is off after the next start.*uninstall.sh" "$TMP/out" || fail "$(cat "$TMP/out")"
    eq log "$(log)" ""
done
new "no timeout program: old line goes"
old_patch
PATH=$TMP/notimeout:$PATH svc patch
eq exit $? 5
same

# --- what the launcher gets ---

boot() { : >"$LOG"; "$PUSH3_INITD" start >/dev/null 2>&1; }

new "hook path exported when the guard prints it"
svc patch
boot
eq start "$(log)" "start:$HOOK "

new "hook file not there"
svc patch
rm "$HOOK"
boot
eq start "$(log)" "start:none "

new "guard missing"
svc patch
rm "$TMP/hack/start-guard"
boot
eq start "$(log)" "start:none "

new "guard empty"
svc patch
guard </dev/null
boot
eq start "$(log)" "start:none "

new "guard with syntax error"
svc patch
echo 'if then ((' | guard
boot
eq start "$(log)" "start:none "

new "guard prints another path"
svc patch
: >"$TMP/hack/other.so"
echo "echo $TMP/hack/other.so" | guard
boot
eq start "$(log)" "start:none "

new "guard sleeps 10 s"
svc patch
printf 'exec sleep 10\necho %s\n' "$HOOK" | guard
T0=$(cut -d. -f1 /proc/uptime)
boot
T1=$(cut -d. -f1 /proc/uptime)
eq start "$(log)" "start:none "
[ $((T1 - T0)) -le 6 ] || fail "start took $((T1 - T0)) s"

# A later push3 may be strict
strict() { sed '1a\
set -eu' "$TMP/orig" >"$PUSH3_INITD"; svc patch || fail "patch: exit $?"; }

new "set -eu in push3: guard says yes"
strict
boot
eq start "$(log)" "start:$HOOK "

new "set -eu in push3: guard missing"
strict
rm "$TMP/hack/start-guard"
boot
eq start "$(log)" "start:none "

new "set -eu in push3: guard fails"
strict
printf 'echo %s\nexit 1\n' "$HOOK" | guard
boot
eq start "$(log)" "start:none "

new "set -eu in push3: guard timed out"
strict
echo 'exec sleep 10' | guard
boot
eq start "$(log)" "start:none "

# --- trouble with push3 ---

new "push3 that nobody can run stays as it is"
chmod 644 "$PUSH3_INITD"
svc patch && fail "exit 0"
same

new "many at once"
for I in 1 2 3 4 5 6; do
    sh "$TMP/service" patch >/dev/null 2>&1 &
    sh "$TMP/service" stop >/dev/null 2>&1 &
done
wait
[ -x "$PUSH3_INITD" ] || fail "cannot be run"
cmp -s "$TMP/orig" "$PUSH3_INITD" || cmp -s "$TMP/once" "$PUSH3_INITD" || fail "mixed file"
eq "no leftovers" "$(ls "$TMP" | grep 'push3\.push' | tr '\n' ' ')" ""

new "push3 without the start line stays as it is"
echo 'echo other' >"$PUSH3_INITD"
svc apply && fail "exit 0"
eq file "$(cat "$PUSH3_INITD")" "echo other"

new "result fails sh -n: file stays, no restart"
start_app
{ cat "$TMP/orig"; echo 'if then'; } >"$PUSH3_INITD"
cp "$PUSH3_INITD" "$TMP/broken"
svc apply && fail "exit 0"
cmp -s "$TMP/broken" "$PUSH3_INITD" || fail "file changed"
eq log "$(log)" ""
eq "no leftovers" "$(ls "$TMP" | grep 'push3\.push' | tr '\n' ' ')" ""

# --- when it restarts ---

new "start at boot does not restart"
echo 1 >"$PUSH3_PIDFILE" # number from before the reboot, now another program
svc start || fail "exit $?"
eq log "$(log)" ""
eq line "$(lines "$MARKER")" 1

new "start never restarts: a system update can be running"
start_app
svc start || fail "exit $?"
eq log "$(log)" ""
eq line "$(lines "$MARKER")" 1
running || fail "app does not run"
old_patch
svc start || fail "old line: exit $?"
eq "old line: log" "$(log)" ""
grep -q 'start-guard 2>/dev/null' "$PUSH3_INITD" || fail "old line stays"

new "boot, we are before push3 (S20): this start has the guard already"
svc start || fail "exit $?"
"$PUSH3_INITD" start >/dev/null 2>&1
eq log "$(log)" "start:$HOOK "

new "boot, we are after push3 (S99): this start goes on, the next one has the guard"
"$PUSH3_INITD" start >/dev/null 2>&1
svc start || fail "exit $?"
eq log "$(log)" "start:none "
end_app
"$PUSH3_INITD" start >/dev/null 2>&1
eq "next start" "$(log)" "start:none start:$HOOK "

new "shutdown after push3 (K20 after K19): lines stay"
svc patch
end_app
RUNLEVEL=6 svc stop || fail "exit $?"
eq line "$(lines "$MARKER")" 1

new "stop and start, as the original's installer does"
svc patch
start_app
svc stop || fail "stop: exit $?"
same
eq "stop" "$(log)" "planned stop start:none "
: >"$LOG"
svc stop
eq "second stop" "$(log)" ""
svc start || fail "start: exit $?"
eq "start" "$(log)" ""
eq line "$(lines "$MARKER")" 1
running || fail "app does not run"

new "apply restarts once and writes planned"
svc patch
start_app
svc apply || fail "exit $?"
eq log "$(log)" "$ONCE"
running || fail "app does not run"
svc status || fail "status"

new "restart restarts once"
start_app
svc restart || fail "exit $?"
eq log "$(log)" "$ONCE"
eq line "$(lines "$MARKER")" 1

# push3 stop is kill -9: Live would ask "recover your work?" at its next start

new "apply: Live quits by itself before the stop"
start_live
svc apply || fail "exit $?: $(cat "$TMP/out")"
eq log "$(log)" "planned live:quit planned stop start:$HOOK "
[ -d "/proc/$OLD" ] && fail "old Live still runs"
grep -q "Look at your Push" "$TMP/out" && fail "asks the user for nothing: $(cat "$TMP/out")"
running || fail "app not back"

new "apply: Live asks if it should save: we wait, tell the user, then go on"
: >"$LOG.asks"
start_live
PUSH3_QUIT_WAIT=4 svc apply || fail "exit $?: $(cat "$TMP/out")"
eq log "$(log)" "planned live:asks planned stop start:$HOOK "
grep -q "^Look at your Push: if Live asks to save your Set, answer there. Waiting up to 4 seconds.$" "$TMP/out" || fail "no word to the user: $(cat "$TMP/out")"
grep -q "^Live did not quit" "$TMP/out" || fail "does not say that it went on: $(cat "$TMP/out")"
running || fail "app not back"

new "apply: a program named Live that the launcher did not start gets no signal"
start_app
/opt/push3/Live -- /opt/push3/live-stub --crashpad-fd 5 >/dev/null 2>&1 &
OTHER=$!
sleep 0.5
svc apply || fail "exit $?: $(cat "$TMP/out")"
eq log "$(log)" "$ONCE"
[ -d "/proc/$OTHER" ] || fail "it was ended"
kill -9 "$OTHER" 2>/dev/null

new "stop: Live quits by itself before the stop"
svc patch || fail "patch"
start_live
svc stop || fail "exit $?: $(cat "$TMP/out")"
eq log "$(log)" "planned live:quit planned stop start:none "
[ -d "/proc/$OLD" ] && fail "old Live still runs"

new "apply without a running app: patch only, exit 4"
svc apply
eq exit $? 4
eq log "$(log)" ""
eq line "$(lines "$MARKER")" 1

new "first start fails: try again"
start_app
: >"$LOG.nostart"
svc apply || fail "exit $?"
eq log "$(log)" "${ONCE}planned start:$HOOK "
running || fail "app does not run"

new "logs folder missing"
svc patch
start_app
rm -rf "$TMP/logs"
svc stop || fail "stop: exit $?"
eq stop "$(log)" "planned stop start:none "
echo file >"$TMP/logs" # cannot be made
: >"$LOG"
svc apply || fail "apply: exit $?"
eq apply "$(log)" "$ONCE"

new "log not writable"
mkdir -p "$TMP/logs/push-display.log" # a folder: root cannot write it either
start_app
svc apply || fail "apply: exit $?"
eq apply "$(log)" "$ONCE"
: >"$LOG"
svc stop || fail "stop: exit $?"
eq stop "$(log)" "planned stop start:none "

new "Push3 runs but pid file cannot be written: started once"
start_app
: >"$LOG.nopid"
svc apply || fail "exit $?"
rm "$LOG.nopid"
eq log "$(log)" "$ONCE"

new "Push3 does not start: three tries, exit 3"
start_app
: >"$LOG.neverstart"
echo 'sleep 60' >"$TMP/push3-launcher.pyc" # somebody else with that name in the arguments
sh "$TMP/push3-launcher.pyc" &
echo $! >>"$LOG.pids"
svc apply
eq exit $? 3
rm "$LOG.neverstart"
eq starts "$(grep -c start: "$LOG")" 3

new "connection lost between stop and start"
start_app
svc apply &
SVC=$!
I=0
until grep -q stop "$LOG"; do I=$((I + 1)); [ $I -lt 100 ] || fail "no stop"; sleep 0.05; done
for P in /proc/[0-9]*; do
    case $(tr '\0' ' ' 2>/dev/null <"$P/cmdline") in
        *"$TMP/service apply"*) kill -HUP "${P#/proc/}"; kill -TERM "${P#/proc/}" ;;
    esac
done
wait $SVC
running || fail "app does not run"

new "shutdown changes nothing"
svc patch
start_app
RUNLEVEL=0 svc stop || fail "exit $?"
eq log "$(log)" ""
eq line "$(lines "$MARKER")" 1

# Guard and service together. Watcher has its own test.
new "real guard: own restarts are not failed starts"
cp "$SRC/start-guard" "$TMP/hack/"
echo 'exit 0' >"$TMP/hack/guard-watch"
echo 9.9 >"$TMP/hack/known-os"
echo 'VERSION_ID="push-v9.9"' >"$GUARD_OS_RELEASE"
start_app
for I in 1 2 3 4; do svc apply || fail "exit $?"; done
eq last "$(cat "$TMP/hack/guard/last")" on
eq starts "$(cat "$TMP/hack/guard/starts")" 1
eq hook "$(tail -n 1 "$LOG")" "start:$HOOK"

# --- taking it away ---

new "today's uninstall removes the lines completely"
svc patch
sed -i "/$MARKER/d" "$PUSH3_INITD"
sed -i '/export LD_PRELOAD.*push_hook/d' "$PUSH3_INITD"
same

new "stop gives the original file back byte for byte"
svc patch
svc stop || fail "exit $?"
same
eq log "$(log)" ""
old_patch
svc stop || fail "old line: exit $?"
same
svc status && fail "status says running"
sed "s|^    start-stop-daemon|$MARKER\\
H=\$(sh $TMP/hack/start-guard 2>/dev/null); [ \"\$H\" = $HOOK ] \\&\\& export LD_PRELOAD=\"\$H\" # push_hook\\
&|" "$TMP/orig" >"$PUSH3_INITD"
eq "line of the first version" "$(lines '); \[.*export LD_PRELOAD')" 1
svc stop || fail "first version: exit $?"
same

end_app
rm -rf "$TMP"
echo "service_test: ok"
