# Runs on the Push as root, from uninstall.sh: every plugin that our live link stands in front of goes
# back to .vst3, ours goes away. DATA=/data is set before it. Nothing to do: Live is not touched.
# PURGE=1: Windows plugins go too, those that Push Manager made (daemon/src/plugins/windows.rs), and the
# link to our yabridge. Same stop of Live for all.
# Says "kept NAME" for a Windows plugin that the user changed, "linked NAME" for one that the user put over
# our link. Exit not 0: nothing is lost, run it again.
# Which bundle is ours: same rule as daemon/src/plugins/links.rs, all files must have the hash in link.txt.
LC_ALL=C
export LC_ALL
VST3=$DATA/.vst3
LINKED=$DATA/.vst3-linked
WHERE=Contents/x86_64-linux/link.txt
NL='
'

hash_of() { # hash of a bundle without its link.txt
    cd "$1" && find . -type f ! -name link.txt | sed 's#^\./##' | sort | while IFS= read -r F; do
        S=$(sha256sum <"$F")
        printf '%s %s %s\n' "${#F}" "$F" "${S%% *}"
    done | sha256sum | cut -d' ' -f1
}
ours() {
    [ ! -L "$1" ] && [ -f "$1/$WHERE" ] || return 1
    [ -z "$(find "$1" ! -type f ! -type d)" ] || return 1
    [ "$(sed -n 3p "$1/$WHERE")" = "$(hash_of "$1")" ]
}
there() { [ -e "$1" ] || [ -L "$1" ]; }
live_runs() { # only the first two words: our own command line has these names in it too
    for P in /proc/[0-9]*; do
        WORDS=$(tr '\n\0' ' \n' 2>/dev/null <"$P/cmdline" | head -n 2)
        case $WORDS in
            /opt/push3/Live | /opt/push3/Live"$NL"* | /opt/push3/Push3 | /opt/push3/Push3"$NL"*) return 0 ;;
            *"$NL"*/push3-launcher.py*) return 0 ;;
        esac
    done
    return 1
}
planned() { sh "$DATA/push-hack/hacks/push-display/start-guard" planned >/dev/null 2>&1; }

windows() { [ ! -L "$1" ] && [ -f "$1/Contents/push-hack-windows" ]; }
as_we_made_it() { # state.json has its hash. Not there: not ours any more. $2: it is behind our link, there
    H=$(hash_of "${2:-$1}") && [ -z "$(find "${2:-$1}" ! -type f ! -type d)" ] &&
        grep -qF -e "\"$1\": \"$H\"" -e "\"$1\":\"$H\"" "$DATA/push-hack/plugins/state.json" 2>/dev/null
}

YABRIDGE=$DATA/.local/share/yabridge
DROP=
if [ -n "${PURGE:-}" ]; then
    for B in "$VST3"/*.vst3; do
        windows "$B" || continue
        REAL=$B
        ! ours "$B" || ! there "$LINKED/${B##*/}" || REAL=$LINKED/${B##*/}
        if as_we_made_it "$B" "$REAL"; then DROP=1; else echo "kept ${B##*/}"; fi
    done
    case $(readlink "$YABRIDGE") in "$DATA/push-hack/"*) ;; *) YABRIDGE= ;; esac
else
    YABRIDGE=
fi
[ -d "$LINKED" ] || [ -n "$DROP$YABRIDGE" ] || exit 0
# Two may not change the same bundles
[ ! -x /etc/init.d/push-hack-push-manager ] || /etc/init.d/push-hack-push-manager stop >/dev/null 2>&1
N=0
while pidof push-manager >/dev/null 2>&1; do
    N=$((N + 1))
    [ $N -le 10 ] || { echo "push-manager does not stop" >&2; exit 1; }
    sleep 1
done

MOVE=$DROP
for B in "$LINKED"/*.vst3; do
    there "$B" && ! ours "$B" && MOVE=1
done
WAS=
if [ -n "$MOVE" ] && live_runs; then
    WAS=1
    # Connection lost now: go on, else no Live
    trap : HUP INT TERM PIPE
    planned
    # Without a change in the Set it ends by itself then: no question about a crash at the next start
    for P in /proc/[0-9]*; do
        [ "$(tr '\0' '\n' 2>/dev/null <"$P/cmdline" | head -n 1)" = /opt/push3/Live ] || continue
        kill "${P#/proc/}" 2>/dev/null
        N=0
        while [ -d "$P" ] && [ $N -lt 5 ]; do N=$((N + 1)); sleep 1; done
    done
    /etc/init.d/push3 stop </dev/null >/dev/null 2>&1
    N=0
    while live_runs; do
        N=$((N + 1))
        [ $N -le 30 ] || { echo "Live does not stop" >&2; exit 1; }
        sleep 1
    done
fi

BAD=0
for B in "$LINKED"/*.vst3; do
    there "$B" && ! ours "$B" || continue
    NAME=${B##*/}
    # An empty place: a cut in here, or somebody deleted ours
    if ours "$VST3/$NAME"; then
        OUT=$LINKED/$NAME.out
        ! there "$OUT" || ! ours "$OUT" || rm -rf "$OUT"
        there "$OUT" && { BAD=1; continue; }
        mv "$VST3/$NAME" "$OUT" || { BAD=1; continue; }
        mv "$B" "$VST3/$NAME" || { mv "$OUT" "$VST3/$NAME"; BAD=1; }
    elif there "$VST3/$NAME"; then
        echo "linked $NAME"
    else
        mv "$B" "$VST3/$NAME" || BAD=1
    fi
done
if [ -n "$DROP" ]; then
    for B in "$VST3"/*.vst3; do
        ! windows "$B" || ! as_we_made_it "$B" || rm -rf "$B" || BAD=1
    done
fi
[ -z "$YABRIDGE" ] || rm -f "$YABRIDGE" || BAD=1
# Ours, if nobody changed it: it lets the plugins behind our link open their editor
EDITORS=$LINKED/yabridge.toml
if [ -f "$EDITORS" ] && [ ! -L "$EDITORS" ] && [ "$(cat "$EDITORS")" = '["*"]
editor_enabled = true' ]; then
    rm -f "$EDITORS" || BAD=1
fi
sync

if [ -n "$WAS" ]; then
    sleep 2
    planned
    /etc/init.d/push3 start </dev/null >/dev/null 2>&1
    N=0
    while ! live_runs; do
        N=$((N + 1))
        [ $N -le 10 ] || { echo "the Push app does not start" >&2; exit 1; }
        sleep 1
    done
fi

# Ours that nobody needs now
for B in "$LINKED"/*; do
    ! ours "$B" || rm -rf "$B"
done
rmdir "$LINKED" 2>/dev/null
exit $BAD
