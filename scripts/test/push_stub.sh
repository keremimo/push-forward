#!/bin/bash
# A made-up Push for tests: source this. Everything in the temp folder $R.
# ssh and scp are stubs: never a real Push, never the real /etc or /data.
REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
NAME=$(. "$REPO/brand.env" && echo "$NAME")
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
# Numbers in the three service scripts, as "1 1 1 ". Same lines as InstalledLayout in Go
layouts() {
    for P in push-manager push-catalog push-display; do
        echo "$(sed -n 's/^# push-hack-layout: \([0-9][0-9]*\)$/\1/p' "$R/etc/init.d/push-hack-$P" 2>/dev/null)"
    done | tr '\n' ' '
}
LAYOUT=$(sed -n 's/^ *"layout": *\([0-9]*\),*$/\1/p' "$REPO/releasemeta.json")
run() { : >"$LOG"; bash "$REPO/$1" "${@:2}" >"$R/out" 2>&1; }

# --- stubs ---

mkdir -p "$R/bin" "$R/home"
PATH=$R/bin:$PATH
# Paths of the Push -> paths in our folder
cat >"$R/bin/there" <<'END'
#!/bin/sh
exec sed -E "s#(^|[^A-Za-z0-9_/.])/(etc|data|var)/#\1$R/\2/#g; s#(^|[^A-Za-z0-9_/.])/data([^A-Za-z0-9_-]|\$)#\1$R/data\2#g; s#/proc/1/comm#$R/init#g"
END
# $LOG.newkey: the Push has a new host key. $LOG.cut: connection is lost at the command
# with this text.
cat >"$R/bin/ssh" <<'END'
#!/bin/sh
KEYS=ask
while :; do
    case $1 in
        -n) shift ;;
        -o) case $2 in StrictHostKeyChecking=*) KEYS=${2#*=} ;; esac; shift 2 ;;
        -i) shift 2 ;;
        *) break ;;
    esac
done
WHO=${1%@*}; shift
printf '%s\n' "$WHO: $(printf '%s' "$*" | tr '\n' ' ')" >>"$LOG" # echo makes a NUL of \0
if [ -e "$LOG.newkey" ]; then
    echo "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @" >&2
    # as the real one: "no" goes on with a changed key
    [ "$KEYS" = no ] || { echo "Host key verification failed." >&2; exit 255; }
elif [ -e "$LOG.nokey" ] && [ "$KEYS" = ask ]; then
    echo "Host key verification failed." >&2; exit 255
fi
if [ -e "$LOG.cut" ]; then
    case $* in *"$(cat "$LOG.cut")"*) echo "Connection closed" >&2; exit 255 ;; esac
fi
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
    # Real ones do not run everywhere. $R/program: what stands in for them
    */push-manager | */push-catalog) [ -d "$1" ] || { cat "$R/program" >"$TO" 2>/dev/null || printf '#!/bin/sh\n' >"$TO"; exit; } ;;
    */init.d/* | */start-guard* | */guard-watch*) there <"$1" >"$TO"; exit ;;
esac
exec cp -r "$1" "$TO"
END
cat >"$R/bin/start-stop-daemon" <<'END'
#!/bin/sh
echo "start:${LD_PRELOAD:-none}" >>"$LOG"
unset LD_PRELOAD
[ -e "$LOG.nostart" ] && exit 1
sh "$R/push3-launcher.py" </dev/null >/dev/null 2>&1 &
echo $! >"$R/var/lib/push3.pid"
END
# Old key gone = no key known. Never the real one: it takes ~ from the user, not from HOME.
printf '#!/bin/sh\necho "ssh-keygen $*" >>"$LOG"\n[ "$1" != -R ] || [ -e "$LOG.keepkey" ] || mv "$LOG.newkey" "$LOG.nokey"\n' >"$R/bin/ssh-keygen"
printf '#!/bin/sh\necho stop >>"$LOG"\n' >"$R/bin/ps" # push3 stop asks ps for children
printf '#!/bin/sh\nexec /bin/sleep 0.1\n' >"$R/bin/sleep"
# A Push has no systemd, also if this computer has it
echo init >"$R/init"
printf '#!/bin/sh\nexit 127\n' >"$R/bin/systemctl"
for STUB in chown sync; do printf '#!/bin/sh\n' >"$R/bin/$STUB"; done
cat >"$R/bin/update-rc.d" <<'END'
#!/bin/sh
[ "$1" = -f ] && shift
mkdir -p "$R/etc/rc5.d"
case $2 in
    defaults) ln -sf "../init.d/$1" "$R/etc/rc5.d/S20$1" ;;
    remove) rm -f "$R/etc/rc5.d/"*"$1" ;;
esac
END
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
