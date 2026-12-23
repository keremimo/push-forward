#!/bin/sh
# Test start-guard and guard-watch with made-up folders. Run: make test-guard
# No root: root write in read-only folder too.
SRC=$(cd "$(dirname "$0")/.." && pwd)
TMP=$(mktemp -d)
export GUARD_DIR="$TMP/hack" GUARD_PROC="$TMP/proc" GUARD_OS_RELEASE="$TMP/os-release"
export GUARD_PIDFILE="$TMP/push3.pid" GUARD_TICK=0.05
G=$GUARD_DIR/guard
HOOK=$GUARD_DIR/push_hook.so
BOOT=11111111-2222-3333-4444-555555555555

# --- helpers ---

fail() { echo "FAIL: $CASE: $*"; end_watchers; exit 1; }

eq() { [ "$2" = "$3" ] || fail "$1: want '$3', got '$2'"; }

state() { cat "$G/$1" 2>/dev/null; }

# Real watchers alive now. Zombie have empty cmdline.
watchers() {
    for F in /proc/[0-9]*/cmdline; do
        case $(tr '\0' ' ' 2>/dev/null <"$F") in
            *guard-watch*) F=${F%/cmdline}; echo "${F##*/}" ;;
        esac
    done 2>/dev/null
}

end_watchers() { for W in $(watchers); do kill "$W" 2>/dev/null; done; }

# $1 seconds, rest: command that must become true
soon() {
    TRIES=$(($1 * 20)); shift
    while ! "$@"; do
        TRIES=$((TRIES - 1))
        [ "$TRIES" -gt 0 ] || return 1
        sleep 0.05
    done
}

# Fake process: number, name, command line words
proc() {
    mkdir -p "$GUARD_PROC/$1"
    echo "$2" >"$GUARD_PROC/$1/comm"
    N=$1; shift 2
    printf '%s\0' "$@" >"$GUARD_PROC/$N/cmdline"
}
gone() { rm -rf "${GUARD_PROC:?}/$1"; }

uptime_is() { echo "$1.57 999.00" >"$GUARD_PROC/uptime"; }

os_is() { printf 'ID=abletonos\nVERSION_ID="abletonos-x86_64-intel-v%s"\nNAME=x\n' "$1" >"$GUARD_OS_RELEASE"; }

fresh() {
    end_watchers
    [ ! -d "$G" ] || chmod 755 "$G"
    rm -rf "$GUARD_DIR" "$GUARD_PROC" "$GUARD_PIDFILE"
    mkdir -p "$G" "$GUARD_PROC/sys/kernel/random"
    cp "$SRC/start-guard" "$SRC/guard-watch" "$SRC/known-os" "$GUARD_DIR/" 2>/dev/null
    echo "$BOOT" >"$GUARD_PROC/sys/kernel/random/boot_id"
    uptime_is 500
    os_is 3.23
    proc 1 init init
    # Neighbours, none is Live or Push3. As on a Push, last two made up.
    proc 20 XPython3Exe /opt/push3/XPython3Exe /opt/push3/push3-launcher.pyc
    proc 21 PushWebServiceC /opt/push3/PushWebServiceCli --x
    proc 22 'Ableton Index' '/opt/push3/Ableton Index' --x
    proc 23 'Ableton Plugin ' '/opt/push3/Ableton Plugin Scanner' --x
    proc 24 tool /usr/bin/tool /opt/push3/Live
    proc 25 tool /usr/bin/tool /opt/push3/Push3
    proc 26 MainThread /opt/push3/LiveOther --x
    proc 27 kworker
    : >"$GUARD_PROC/27/cmdline"
}

guard() {
    OUT=$(sh "$GUARD_DIR/start-guard" "$@" 2>/dev/null)
    eq 'exit code' $? 0
}

hook_on() { eq output "$OUT" "$HOOK"; eq last "$(state last)" on; }
hook_off() {
    eq output "$OUT" ''
    eq last "$(state last)" "$1"
    eq watchers "$(watchers)" ''
}

# Run the watcher here, no real time. Each sleep is one tick: "$1" gets the tick number.
watch() {
    echo $$ >"$G/watch.pid"
    rm -f "$TMP/syncs"
    (
        STEP=$1 TICKS=0
        sync() { echo "sync, off=$(state off)" >>"$TMP/syncs"; }
        sleep() {
            [ "$1" = 0.05 ] || exit 9
            TICKS=$((TICKS + 1))
            echo "$TICKS" >"$TMP/ticks"
            "$STEP" "$TICKS"
        }
        . "$GUARD_DIR/guard-watch"
    ) 2>/dev/null
    eq 'watcher exit code' $? 0
}

# Names and command lines as seen on a Push
live() { proc "$1" MainThread /opt/push3/Live --crashpad-fd 5; }
push3() { proc "$1" Push3 /opt/push3/Push3 --use-native-sentry --faceless; }
apps() { live 100; push3 200; }
new_live() { gone "$1"; live "$2"; }

# --- guard ---

known_version() {
    guard; hook_on
    eq starts "$(state starts)" 1
    eq os "$(state os)" 3.23
}
unknown_version() {
    os_is 3.24; guard; hook_off version
    eq os "$(state os)" 3.24
    eq starts "$(state starts)" ''
    # Part is no match, dot is no wildcard
    os_is 3.2; guard; hook_off version
    echo 3x24 >>"$GUARD_DIR/known-os"
    os_is 3.24; guard; hook_off version
}
allowed_version() {
    os_is 3.24; echo 3.24 >"$G/allowed-os"; guard; hook_on
    os_is 3.25; end_watchers; guard; eq output "$OUT" ''
    eq last "$(state last)" version
}
no_os_release() {
    rm "$GUARD_OS_RELEASE"; guard; hook_off version
    echo 'VERSION_ID=3.23' >"$GUARD_OS_RELEASE"; guard; hook_off version
}
off_update() { echo update >"$G/off"; echo 5 >"$G/starts"; guard; hook_off update; eq off "$(state off)" update; }
off_crashes() { echo crashes >"$G/off"; echo 1 >"$G/starts"; guard; hook_off crashes; eq starts "$(state starts)" 1; }
off_garbage() {
    echo '???' >"$G/off"; guard; hook_off crashes
    : >"$G/off"; guard; hook_off crashes
}
starts_2() { echo 2 >"$G/starts"; guard; hook_on; eq starts "$(state starts)" 3; }
starts_3() {
    echo 3 >"$G/starts"; guard; hook_off crashes
    eq off "$(state off)" crashes
    eq starts "$(state starts)" 3
}
starts_abc() {
    for S in abc 08 -1 ''; do
        echo "$S" >"$G/starts"; guard; hook_on
        eq "starts after '$S'" "$(state starts)" 1
    done
}
read_only() {
    echo 1 >"$G/starts"; echo on >"$G/last"
    chmod 555 "$G"
    ! touch "$G/x" 2>/dev/null || fail 'can write, run without root'
    guard
    eq output "$OUT" ''
    eq watchers "$(watchers)" ''
}
launcher_runs() {
    guard; hook_on
    W=$(watchers)
    proc 300 XPython3Exe /opt/push3/XPython3Exe push3-launcher.pyc
    echo 300 >"$GUARD_PIDFILE"
    guard planned
    guard; hook_on
    eq starts "$(state starts)" 1
    eq watchers "$(watchers)" "$W"
    [ -e "$G/planned" ] || fail 'planned is gone'
    echo version >"$G/last"; guard; eq output "$OUT" ''
}
stale_pidfile() {
    proc 300 bash bash; echo 300 >"$GUARD_PIDFILE"
    guard; hook_on
    eq starts "$(state starts)" 1
}
planned_fresh() {
    echo 2 >"$G/starts"
    guard planned
    eq output "$OUT" ''
    eq planned "$(state planned)" "$BOOT 500"
    uptime_is 620; guard; hook_on
    eq starts "$(state starts)" 2
    [ ! -e "$G/planned" ] || fail 'planned stays'
}
planned_old() {
    echo 2 >"$G/starts"; guard planned
    uptime_is 621; guard; hook_on
    eq starts "$(state starts)" 3
    [ ! -e "$G/planned" ] || fail 'planned stays'
}
planned_other_boot() {
    echo 2 >"$G/starts"; echo "other-boot 499" >"$G/planned"
    guard; hook_on
    eq starts "$(state starts)" 3
    [ ! -e "$G/planned" ] || fail 'planned stays'
}
planned_5_times() {
    guard; hook_on
    for I in 1 2 3 4 5; do
        uptime_is $((500 + I * 10)); guard planned; guard; hook_on
        eq "starts, restart $I" "$(state starts)" 1
    done
}
returns_fast() {
    A=$(cut -d' ' -f1 /proc/uptime | tr -d .)
    # As init script call it
    OUT=$(timeout 3 sh "$GUARD_DIR/start-guard" 2>&1)
    B=$(cut -d' ' -f1 /proc/uptime | tr -d .)
    hook_on
    [ $((B - A)) -lt 100 ] || fail "took $(((B - A) * 10)) ms"
    [ -n "$(watchers)" ] || fail 'no watcher'
}
old_watcher_ends() {
    guard
    OLD=$(state watch.pid)
    is_watcher() { [ "$(watchers)" = "$1" ]; }
    soon 2 is_watcher "$OLD" || fail "want watcher $OLD, got '$(watchers)'"
    proc "$OLD" sh sh "$GUARD_DIR/guard-watch"
    guard
    NEW=$(state watch.pid)
    [ "$NEW" != "$OLD" ] || fail 'same watcher'
    soon 2 is_watcher "$NEW" || fail "want only $NEW, got '$(watchers)'"
}
foreign_process() {
    sleep 30 & F=$!
    proc "$F" sleep sleep 30
    echo "$F" >"$G/watch.pid"
    guard; hook_on
    sleep 0.1
    [ -n "$(tr '\0' ' ' <"/proc/$F/cmdline")" ] || fail 'killed'
    kill "$F"
}
healthy() { [ "$(state starts)" = 0 ]; }
guard_starts_real_watcher() {
    apps; guard; hook_on
    soon 5 healthy || fail "starts is '$(state starts)'"
}

no_watcher() {
    eq output "$OUT" ''
    eq last "$(state last)" 'off watcher'
    eq starts "$(state starts)" "$1"
    eq off "$(state off)" ''
    eq watchers "$(watchers)" ''
}
watcher_missing() {
    rm "$GUARD_DIR/guard-watch"
    for I in 1 2 3 4; do guard; no_watcher ''; done
    echo 2 >"$G/starts"; guard; no_watcher 2
}
watcher_broken() {
    echo 'if true; then' >"$GUARD_DIR/guard-watch"; guard; no_watcher ''
    : >"$GUARD_DIR/guard-watch"; guard; no_watcher ''
    cp "$SRC/guard-watch" "$GUARD_DIR/"; chmod 000 "$GUARD_DIR/guard-watch"; guard; no_watcher ''
}
no_nice() {
    mkdir -p "$TMP/bin"
    for C in sh cat cut mkdir tr sed grep mv rm sleep; do ln -sf "$(PATH=/usr/bin:/bin which "$C")" "$TMP/bin/$C"; done
    PATH_WAS=$PATH PATH=$TMP/bin
    ! command -v nice >/dev/null || fail 'nice is there'
    apps; guard; hook_on
    soon 5 healthy || fail "starts is '$(state starts)'"
    PATH=$PATH_WAS
}
# Slow boot: timeout end the guard while it write watch.pid. BusyBox timeout end only
# the guard, not the watcher; the other timeout do that with --foreground.
guard_timed_out() {
    apps; echo 99999 >"$G/watch.pid"
    mkdir -p "$TMP/slow"
    printf '#!/bin/sh\ncase $* in *watch.pid) exec sleep 5 ;; esac\nexec /bin/mv "$@"\n' >"$TMP/slow/mv"
    chmod 755 "$TMP/slow/mv"
    ONLY=--foreground
    timeout --foreground 1 true 2>/dev/null || ONLY=
    PATH_WAS=$PATH PATH=$TMP/slow:$PATH
    A=$(cut -d' ' -f1 /proc/uptime | tr -d .)
    OUT=$(timeout $ONLY 1 sh "$GUARD_DIR/start-guard" 2>/dev/null)
    B=$(cut -d' ' -f1 /proc/uptime | tr -d .)
    PATH=$PATH_WAS
    eq output "$OUT" ''
    eq watch.pid "$(state watch.pid)" ''
    soon 5 healthy || fail "starts is '$(state starts)'"
    # Stuck mv must not hold the pipe of the init script
    [ $((B - A)) -lt 300 ] || fail "took $(((B - A) * 10)) ms"
}
# Same for each other child: $1 = program, $2 = its arguments that hang
no_pipe_held() {
    fresh; apps
    rm -rf "$TMP/slow"; mkdir -p "$TMP/slow"
    REAL=$(which "$1")
    printf '#!/bin/sh\ncase $* in %s) exec sleep 5 ;; esac\nexec %s "$@"\n' "$2" "$REAL" >"$TMP/slow/$1"
    chmod 755 "$TMP/slow/$1"
    PATH_WAS=$PATH PATH=$TMP/slow:$PATH
    A=$(cut -d' ' -f1 /proc/uptime | tr -d .)
    OUT=$(timeout $ONLY 1 /bin/sh "$GUARD_DIR/start-guard" $3 2>/dev/null)
    B=$(cut -d' ' -f1 /proc/uptime | tr -d .)
    PATH=$PATH_WAS
    rm -rf "$TMP/slow"
    eq "output, $1 hangs" "$OUT" ''
    [ $((B - A)) -ge 90 ] || fail "$1 did not hang"
    [ $((B - A)) -lt 300 ] || fail "$1: took $(((B - A) * 10)) ms"
}
children_hold_no_pipe() {
    ONLY=--foreground
    timeout --foreground 1 true 2>/dev/null || ONLY=
    no_pipe_held mkdir '*'
    no_pipe_held mkdir '*' planned
    no_pipe_held rm '*'
    no_pipe_held grep '*known-os*'
    no_pipe_held sh '-n*'
}
# starts is a folder: put must refuse, and old "on" must not stay
failed_write() {
    echo on >"$G/last"; mkdir "$G/starts"
    guard
    eq output "$OUT" ''
    eq last "$(state last)" ''
    eq 'files in the folder' "$(ls -A "$G/starts")" ''
}

# --- watcher ---

# Sleep 13 comes after the look at 60 s
until_60() { [ "$1" -lt 13 ] || exit 0; }
until_59() { [ "$1" -lt 12 ] || exit 0; }
w_60() { apps; echo 2 >"$G/starts"; watch until_60; eq starts "$(state starts)" 0; }
w_59() { apps; echo 2 >"$G/starts"; watch until_59; eq starts "$(state starts)" 2; }

w_no_live() { apps; gone 100; echo 2 >"$G/starts"; watch :; eq starts "$(state starts)" 2; }
w_no_push3() { apps; gone 200; echo 2 >"$G/starts"; watch :; eq starts "$(state starts)" 2; }

# Real /proc, real programs. docker-init: small, and does not care about its name.
real() {
    cp /sbin/docker-init "/opt/push3/$1" || fail "no $1"
    "/opt/push3/$1" -s -- sleep 30 & R=$!
    started() { case $(tr '\0' ' ' <"/proc/$R/cmdline") in "/opt/push3/$1 "*) ;; *) return 1 ;; esac; }
    soon 2 started "$1" || fail "$1 does not run"
}
w_real_proc() {
    MADE_UP=$GUARD_PROC GUARD_PROC=/proc
    echo 2 >"$G/starts"
    real Push3; R1=$R
    watch until_60; eq 'starts, only Push3' "$(state starts)" 2
    real Live
    watch until_60; eq 'starts, both' "$(state starts)" 0
    kill "$R" "$R1"
    GUARD_PROC=$MADE_UP
}

s_reset() { case $1 in 6) new_live 100 101 ;; 18) exit 0 ;; esac; }
w_new_number_resets() { apps; echo 2 >"$G/starts"; watch s_reset; eq starts "$(state starts)" 2; }

s_blink() { case $1 in 6) gone 100 ;; 7) live 100 ;; 18) exit 0 ;; esac; }
w_missing_resets() { apps; echo 2 >"$G/starts"; watch s_blink; eq starts "$(state starts)" 2; }

# 20 to 80 is 300 s. Healthy before the first: still watching.
s_3_in_300() { case $1 in 20) new_live 100 101 ;; 50) gone 101 ;; 52) new_live 101 102 ;; 80) new_live 102 103 ;; esac; }
w_3_in_300() {
    apps; echo 2 >"$G/starts"; watch s_3_in_300
    eq off "$(state off)" crashes
    eq starts "$(state starts)" 0
    eq 'last tick' "$(cat "$TMP/ticks")" 80
    eq syncs "$(cat "$TMP/syncs")" 'sync, off=crashes'
}
s_push3() { case $1 in 2) gone 200; push3 201 ;; 4) gone 201; push3 202 ;; 6) gone 202; push3 203 ;; esac; }
w_push3() { apps; watch s_push3; eq off "$(state off)" crashes; }

s_2() { case $1 in 2) new_live 100 101 ;; 4) new_live 101 102 ;; 6) gone 200; push3 201 ;; esac; }
w_2() { apps; watch s_2; eq off "$(state off)" ''; }

s_3_in_305() { case $1 in 20) new_live 100 101 ;; 50) new_live 101 102 ;; 81) new_live 102 103 ;; esac; }
w_3_in_305() { apps; watch s_3_in_305; eq off "$(state off)" ''; }

w_ends() { apps; watch :; eq ticks "$(cat "$TMP/ticks")" 120; }

# Listed before the real one, same name, comes and goes: not a new Live
s_twin() { if [ $(($1 % 2)) = 0 ]; then gone 10; else live 10; fi; }
w_known_first() { apps; echo 2 >"$G/starts"; watch s_twin; eq off "$(state off)" ''; eq starts "$(state starts)" 0; }

w_keeps_update() { apps; echo update >"$G/off"; watch s_push3; eq off "$(state off)" update; }

s_replaced() { [ "$1" != 7 ] || echo 99999 >"$G/watch.pid"; }
w_replaced() { apps; watch s_replaced; eq 'last tick' "$(cat "$TMP/ticks")" 7; }

s_no_number() { case $1 in 1) rm "$G/watch.pid" ;; 20) : >"$G/watch.pid" ;; esac; }
w_no_number() {
    apps; echo 2 >"$G/starts"; watch s_no_number
    eq starts "$(state starts)" 0
    eq ticks "$(cat "$TMP/ticks")" 120
}
s_uninstall() { [ "$1" != 7 ] || rm -r "$G"; }
w_folder_gone() { apps; watch s_uninstall; eq 'last tick' "$(cat "$TMP/ticks")" 7; [ ! -e "$G" ] || fail 'folder is back'; }

# Our own restarts. Uptime follows the ticks, note as start-guard write it.
clock() { uptime_is $((500 + $1 * 5)); }
note() { sh "$GUARD_DIR/start-guard" planned; }

s_noted() {
    clock "$1"
    case $1 in 10) note; new_live 100 101 ;; 25) note; new_live 101 102 ;; 40) note; new_live 102 103 ;; esac
}
w_planned_live() {
    apps; watch s_noted
    eq off "$(state off)" ''
    eq ticks "$(cat "$TMP/ticks")" 120
    [ ! -e "$G/planned" ] || fail 'planned stays'
}
s_not_noted() { clock "$1"; case $1 in 10) new_live 100 101 ;; 25) new_live 101 102 ;; 40) new_live 102 103 ;; esac; }
w_same_without_notes() { apps; watch s_not_noted; eq off "$(state off)" crashes; }

# Both restart, Push3 two ticks later. Three times.
s_both() {
    clock "$1"
    case $1 in
        10) note; gone 200; new_live 100 101 ;; 12) push3 201 ;;
        25) note; gone 201; new_live 101 102 ;; 27) push3 202 ;;
        40) note; gone 202; new_live 102 103 ;; 42) push3 203 ;;
    esac
}
w_planned_both() { apps; watch s_both; eq off "$(state off)" ''; }

# New note before the last one is removed: covers again
s_note_each() { clock "$1"; case $1 in 10 | 11 | 12 | 13) note; new_live $((90 + $1)) $((91 + $1)) ;; esac; }
w_new_note() { apps; watch s_note_each; eq off "$(state off)" ''; }

# Note covers 10. Then three crashes: at once, or after both are back.
s_second_at_once() { clock "$1"; case $1 in 10) note; new_live 100 101 ;; 11) new_live 101 102 ;; 12) new_live 102 103 ;; 13) new_live 103 104 ;; esac; }
s_second_later() { clock "$1"; case $1 in 10) note; new_live 100 101 ;; 14) new_live 101 102 ;; 18) new_live 102 103 ;; 22) new_live 103 104 ;; esac; }
s_push3_later() { clock "$1"; case $1 in 10) note; new_live 100 101 ;; 14) gone 200; push3 201 ;; 18) gone 201; push3 202 ;; 22) gone 202; push3 203 ;; esac; }
w_one_note_one_restart() {
    apps; watch s_second_at_once
    eq off "$(state off)" crashes; eq 'last tick' "$(cat "$TMP/ticks")" 13
    for S in s_second_later s_push3_later; do
        fresh; apps; watch "$S"
        eq "off, $S" "$(state off)" crashes; eq "last tick, $S" "$(cat "$TMP/ticks")" 22
    done
}

# Written at tick 2. Tick 26 is 120 s later, 27 is too old.
s_at_120() { clock "$1"; case $1 in 2) note ;; 26) new_live 100 101 ;; 28) new_live 101 102 ;; 30) new_live 102 103 ;; esac; }
s_at_125() { clock "$1"; case $1 in 2) note ;; 27) new_live 100 101 ;; 29) new_live 101 102 ;; 31) new_live 102 103 ;; esac; }
w_note_age() {
    apps; watch s_at_120; eq 'off, 120 s' "$(state off)" ''
    fresh; apps; watch s_at_125; eq 'off, 125 s' "$(state off)" crashes
    [ ! -e "$G/planned" ] || fail 'old note stays'
}
# Bad note: no cover, no crash of the watcher
s_bad_note() { clock "$1"; case $1 in 10 | 20 | 30) echo "$NOTE_IS" >"$G/planned"; new_live $((99 + $1 / 10)) $((100 + $1 / 10)) ;; esac; }
w_bad_note() {
    for NOTE_IS in "other-boot 500" "$BOOT 08" "$BOOT x" "$BOOT" '' "$BOOT 99999"; do
        fresh; apps; watch s_bad_note; eq "off, note '$NOTE_IS'" "$(state off)" crashes
    done
}
# Guard needs the note: watcher leaves it while the programs are gone
s_stop() { clock "$1"; case $1 in 3) note; gone 100; gone 200 ;; 8) exit 0 ;; esac; }
w_note_left_for_guard() { apps; watch s_stop; [ -e "$G/planned" ] || fail 'planned is gone'; }

# --- run ---

run() { CASE=$1; fresh; "$2"; echo "ok: $CASE"; }

run 'known version prints the path, starts=1, last=on' known_version
run 'unknown version' unknown_version
run 'allowed version' allowed_version
run 'no os-release' no_os_release
run 'off=update' off_update
run 'off=crashes' off_crashes
run 'off=garbage' off_garbage
run 'starts=2 prints' starts_2
run 'starts=3 leaves out and writes off' starts_3
run 'starts=abc' starts_abc
run 'guard dir read-only prints nothing' read_only
run 'launcher runs: second call prints the same, starts still 1' launcher_runs
run 'pid file of another process' stale_pidfile
run 'planned fresh: starts 2 stays 2' planned_fresh
run 'planned 121 s old' planned_old
run 'planned from another boot' planned_other_boot
run '5 planned restarts keep the hook' planned_5_times
run 'returns in under 1 s while the watcher runs' returns_fast
run 'a child that hangs does not hold the pipe' children_hold_no_pipe
run 'old watcher ends' old_watcher_ends
run 'a foreign process in watch.pid is not killed' foreign_process
run 'watcher from the guard: healthy in real time' guard_starts_real_watcher
run 'watcher missing: no hook, not counted' watcher_missing
run 'watcher broken: no hook, not counted' watcher_broken
run 'no nice: watcher runs' no_nice
run 'guard ended by timeout before watch.pid: watcher goes on' guard_timed_out
run 'failed write leaves no old last' failed_write
run 'watcher: 60 s same: starts=0' w_60
run 'watcher: 59 s: not' w_59
run 'watcher: Live missing: not healthy' w_no_live
run 'watcher: Push3 missing: not healthy' w_no_push3
run 'watcher: real /proc' w_real_proc
run 'watcher: a new number starts the 60 s again' w_new_number_resets
run 'watcher: a missing Live starts the 60 s again' w_missing_resets
run 'watcher: 3 new numbers in 300 s: off=crashes' w_3_in_300
run 'watcher: 3 new numbers of Push3' w_push3
run 'watcher: 2 new numbers: no off' w_2
run 'watcher: 3 new numbers in more than 300 s: no off' w_3_in_305
run 'watcher: ends after 600 s' w_ends
run 'watcher: known number first' w_known_first
run 'watcher: off=update stays' w_keeps_update
run 'watcher: goes when another one is in watch.pid' w_replaced
run 'watcher: goes on when watch.pid is missing or empty' w_no_number
run 'watcher: goes when the folder is gone' w_folder_gone
run 'watcher: 3 planned restarts of Live: no off' w_planned_live
run 'watcher: the same without notes: off=crashes' w_same_without_notes
run 'watcher: 3 planned restarts of both: no off' w_planned_both
run 'watcher: a new note covers again' w_new_note
run 'watcher: one note does not cover a second restart' w_one_note_one_restart
run 'watcher: note counts for 120 s' w_note_age
run 'watcher: bad note' w_bad_note
run 'watcher: note stays for the guard' w_note_left_for_guard

end_watchers
rm -rf "$TMP"
echo 'guard_test: ok'
