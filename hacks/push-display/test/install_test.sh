#!/bin/bash
# Test install.sh, uninstall.sh and deploy.sh against a made-up Push. Run: make test-guard
# ssh and scp are stubs: they work in a temp folder, never on a Push, never in /etc or /data.
REPO=$(cd "$(dirname "$0")/../../.." && pwd)
R=$(mktemp -d)
export R LOG="$R/log" TERM=xterm HOME="$R/home" PUSH_HOST=stub.invalid
unset PUSH_USER PUSH_SSH_KEY PUSH_HACK_REMOTE_DIR RUNLEVEL LD_PRELOAD
D=$R/data/push-hack/hacks/push-display
PUSH3=$R/etc/init.d/push3
APPLY='root: /etc/init.d/push-hack-push-display apply'

end_app() { [ -s "$R/var/lib/push3.pid" ] && kill -9 "$(cat "$R/var/lib/push3.pid")" 2>/dev/null; }
fail() { echo "FAIL: $CASE: $*"; tail -n 40 "$R/out"; end_app; exit 1; }
eq() { [ "$2" = "$3" ] || fail "$1: want '$3', got '$2'"; }
has() { grep -qF -- "$1" "$R/out"; }
# What happened to the Push app
app() { grep -E '^(stop|start:)' "$LOG" | tr '\n' ' '; }
run() { : >"$LOG"; bash "$REPO/$1" "${@:2}" >"$R/out" 2>&1; }

# --- stubs ---

mkdir -p "$R/bin" "$R/home"
PATH=$R/bin:$PATH
# Paths of the Push -> paths in our folder
cat >"$R/bin/there" <<'END'
#!/bin/sh
exec sed -E "s#(^|[^A-Za-z0-9_/.])/(etc|data|var)/#\1$R/\2/#g; s#(^|[^A-Za-z0-9_/.])/data([^A-Za-z0-9_-]|\$)#\1$R/data\2#g"
END
cat >"$R/bin/ssh" <<'END'
#!/bin/sh
while :; do
    case $1 in
        -n) shift ;;
        -o | -i) shift 2 ;;
        *) break ;;
    esac
done
WHO=${1%@*}; shift
echo "$WHO: $(printf '%s' "$*" | tr '\n' ' ')" >>"$LOG"
exec sh -c "$(printf '%s\n' "$*" | there)"
END
cat >"$R/bin/scp" <<'END'
#!/bin/sh
while :; do
    case $1 in
        -r) shift ;;
        -o | -i) shift 2 ;;
        *) break ;;
    esac
done
TO=$R${2#*:}
echo "scp ${2%@*}: $TO" >>"$LOG"
case $TO in
    */push-manager | */push-catalog) [ -d "$1" ] || { printf '#!/bin/sh\n' >"$TO"; exit; } ;;
    */init.d/* | */start-guard* | */guard-watch*) there <"$1" >"$TO"; exit ;;
esac
exec cp -r "$1" "$TO"
END
cat >"$R/bin/start-stop-daemon" <<'END'
#!/bin/sh
echo "start:${LD_PRELOAD:-none}" >>"$LOG"
unset LD_PRELOAD
sh "$R/push3-launcher.py" </dev/null >/dev/null 2>&1 &
echo $! >"$R/var/lib/push3.pid"
END
printf '#!/bin/sh\necho stop >>"$LOG"\n' >"$R/bin/ps" # push3 stop asks ps for children
printf '#!/bin/sh\nexec /bin/sleep 0.1\n' >"$R/bin/sleep"
for STUB in chown update-rc.d sync; do printf '#!/bin/sh\n' >"$R/bin/$STUB"; done
echo 'while :; do /bin/sleep 1; done' >"$R/push3-launcher.py"
chmod +x "$R/bin/"*
there <"$REPO/hacks/push-display/test/push3.initd" >"$R/orig"

# $1 = AbletonOS version
push() {
    end_app
    rm -rf "$R/etc" "$R/data" "$R/var"
    mkdir -p "$R/etc/init.d" "$R/data" "$R/var/lib" "$R/var/run"
    echo "VERSION_ID=\"push-v$1\"" >"$R/etc/os-release"
    cp "$R/orig" "$PUSH3"
    chmod 755 "$PUSH3"
    "$PUSH3" start >/dev/null 2>&1
}

# --- cases ---

CASE="install over the old fixed line: one restart"
push 3.23
sed "s|^    start-stop-daemon|# push-hack: push-display\\nexport LD_PRELOAD=$D/push_hook.so\\n&|" "$R/orig" >"$PUSH3"
run scripts/install.sh --yes || fail "exit $?"
eq app "$(app)" "stop start:$D/push_hook.so "
eq lines "$(grep -c push_hook "$PUSH3")" 1
grep -q 'start-guard 2>/dev/null' "$PUSH3" || fail "no guard line"
eq "apply is the last thing done" "$(grep -E '^(root|ableton|scp)' "$LOG" | grep -v 'grep -qi' | tail -n 1)" "$APPLY"
has "active ✓" || fail "status not checked"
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
run scripts/uninstall.sh --yes --hack push-display || fail "uninstall: exit $?"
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

CASE="deploy.sh"
push 3.23
echo n | run hacks/push-display/deploy.sh --no-build || fail "no: exit $?"
eq "no: app" "$(app)" ""
eq "no: line" "$(grep -c push_hook "$PUSH3")" 1
echo y | run hacks/push-display/deploy.sh --no-build || fail "yes: exit $?"
eq "yes: app" "$(app)" "stop start:$D/push_hook.so "
run hacks/push-display/deploy.sh --remove || fail "remove: exit $?"
eq "remove: app" "$(app)" "stop start:none "
cmp "$R/orig" "$PUSH3" || fail "push3 is not the original"

end_app
rm -rf "$R"
echo "install_test: ok"
