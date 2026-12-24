# Runs on the Push as root, from uninstall.sh --purge, when Push Manager has stopped: takes away the preset
# files that Push Manager put into the folders of plugins (daemon/src/plugins/originals.rs). The list is
# plugins/originals.json: "path":"SHA-256". DATA=/data is set before it.
# Only a file that still has our hash goes, and only in these folders, through no link. Then empty folders.
# Those in push-hack go with it. Says "kept N" for files that the user changed. Exit not 0: something is left.
LC_ALL=C
export LC_ALL
LIST=$DATA/push-hack/plugins/originals.json
[ -f "$LIST" ] && [ ! -L "$LIST" ] || exit 0
TODO=$(mktemp) || exit 1
trap 'rm -f "$TODO"' EXIT
# One line for each: hash, space, path. In a path, JSON writes \" and \\. One with \n or \u is not from us
grep -oE '"([^"\\]|\\["\\])*":"[0-9a-f]{64}"' "$LIST" |
    sed 's/^"\(.*\)":"\([0-9a-f]*\)"$/\2 \1/; s/\\\(["\\]\)/\1/g' | sort -k 2 >"$TODO"

BAD=0 KEPT=0 LAST= GOOD=
while IFS= read -r LINE; do
    HASH=${LINE%% *} F=${LINE#* }
    # STOP: this one and all above it stay
    case $F in
        *//* | */./* | */../* | */.. | */.) continue ;;
        "$DATA/.local/share/vital/"*) STOP=$DATA/.local/share/vital ;;
        "$DATA/Documents/Surge XT/Patches/"*) STOP="$DATA/Documents/Surge XT/Patches" ;;
        "$DATA/.local/share/surge-xt/"*) STOP=$DATA/.local/share ;;
        *) continue ;;
    esac
    D=${F%/*}
    if [ "$D" != "$LAST" ]; then
        LAST=$D GOOD=
        [ "$(readlink -f "$D")" != "$(readlink -f "$DATA")${D#"$DATA"}" ] || GOOD=1
    fi
    [ -n "$GOOD" ] && [ -f "$F" ] && [ ! -L "$F" ] || continue
    SUM=$(sha256sum <"$F") || { BAD=1; continue; }
    [ "${SUM%% *}" = "$HASH" ] || { KEPT=$((KEPT + 1)); continue; }
    rm -f "$F" || { BAD=1; continue; }
    while [ "$D" != "$STOP" ] && rmdir "$D" 2>/dev/null; do
        D=${D%/*} LAST=
    done
done <"$TODO"
sync
[ $KEPT = 0 ] || echo "kept $KEPT"
exit $BAD
