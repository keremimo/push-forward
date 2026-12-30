#!/bin/sh
# run.sh [CASE...]: inside the container, see bridge/test.sh. /w is root's, we write in /tmp/t only.
set -eu
T=/tmp/t
mkdir -p $T/sdk $T/home/.local/share $T/run $T/vst3 $T/off
export HOME=$T/home TMPDIR=$T/run XDG_RUNTIME_DIR=$T/run
export WINEPREFIX=$T/prefix WINEARCH=win64 WINEDEBUG=-all
export WINEDLLOVERRIDES="mscoree,mshtml=;winemenubuilder.exe=d"
# As on the Push: awake/ is beside the folder that holds yabridge
mkdir -p $T/bridge/runtime $T/bridge/awake
cp -R /w/yabridge $T/bridge/runtime/
ln -s $T/bridge/runtime/yabridge $HOME/.local/share/yabridge

tar -xf vst3_pluginterfaces.tar -C $T/sdk
SDK=$T/sdk/vst3
IIDS="test/iids.cpp $SDK/pluginterfaces/base/funknown.cpp $SDK/pluginterfaces/base/coreiids.cpp"
g++ -std=c++17 -O1 -g -DRELEASE -w -I$SDK -o $T/host test/host.cpp $IIDS -lX11 -ldl -lpthread
x86_64-w64-mingw32-g++-posix -std=c++17 -O1 -DRELEASE -w -I$SDK -shared -static -o $T/plugin.vst3 \
    test/plugin.cpp $IIDS -lole32 -lgdi32
# The same, but it needs a DLL that is not there
echo 'extern "C" __declspec(dllexport) void gone() {}' >$T/gone.cpp
x86_64-w64-mingw32-g++-posix -shared -static -o $T/gone.dll $T/gone.cpp -Wl,--out-implib,$T/libgone.a
x86_64-w64-mingw32-g++-posix -std=c++17 -O1 -DRELEASE -DBRIDGE_GONE -w -I$SDK -shared -static -o $T/missing.vst3 \
    test/plugin.cpp $IIDS -L$T -lgone -lole32 -lgdi32
gcc -O1 -shared -fPIC -o $T/xerror.so test/xerror.c -ldl -lpthread

# Every plugin is there twice: in vst3/ with its editor, in off/ as it is by default
printf '["*"]\neditor_enabled = true\n' >$T/vst3/yabridge.toml
bundle() { # <windows file> <name>
    for dir in vst3 off; do
        mkdir -p "$T/$dir/$2.vst3/Contents/x86_64-win" "$T/$dir/$2.vst3/Contents/x86_64-linux"
        cp "$1" "$T/$dir/$2.vst3/Contents/x86_64-win/$2.vst3"
        cp yabridge/libyabridge-chainloader-vst3.so "$T/$dir/$2.vst3/Contents/x86_64-linux/$2.so"
    done
}
DIR=vst3
so() { echo "$T/$DIR/$1.vst3/Contents/x86_64-linux/$1.so"; }
bundle $T/plugin.vst3 One
bundle $T/plugin.vst3 Two
bundle $T/plugin.vst3 Swap

Xvfb :9 -screen 0 1024x768x24 -nolisten tcp >$T/xvfb.log 2>&1 &
export DISPLAY=:9
wineboot -i >$T/wineboot.log 2>&1 || { cat $T/wineboot.log; exit 1; }
wineserver -w
# Stays, also when a case ends. Else the next one can meet a server that is about to end.
wineserver -p

BAD=0
result() { # <words> <exit code> <log>
    case $2 in
    0) WHAT="ok" ;;
    1) WHAT="FAIL: $(grep -a '^FAIL' "$3" | head -1 | cut -c7-)" ;;
    99 | 124 | 137) WHAT="HANG" ;;
    134) WHAT="CRASH: abort" ;;
    139) WHAT="CRASH: segfault" ;;
    *) WHAT="exit code $2" ;;
    esac
    printf '%-34s %s\n' "$1" "$WHAT"
    grep -a '^  [a-z0-9]' "$3" | grep -av '^  ok$\|what()' | uniq -c | awk '{ n = $1; $1 = ""; print "       " $0 (n > 1 ? " (" n "x)" : "") }' | head -12 || true
    if [ "$2" != 0 ]; then
        BAD=$((BAD + 1))
        [ -z "${VERBOSE-}" ] || tail -40 "$3" | sed 's/^/        | /'
    fi
}
run() { # <words> <case> <plugin> [VAR=value...]
    WORDS=$1 CASE=$2 NAME=$3
    shift 3
    CODE=0
    env "$@" BRIDGE_LIMIT="${LIMIT:-120}" timeout -k 5 $((${LIMIT:-120} + 30)) $T/host "$CASE" "$(so "$NAME")" "$(so Two)" >$T/log 2>&1 || CODE=$?
    if [ "$CASE$CODE" = xerror0 ]; then
        # 100 errors, 20 lines, and Wine's own handler still in front
        { grep -aq 'first handler in .*winex11.so' $T/log && grep -aq 'xerror: still here' $T/log &&
            [ "$(grep -ac 'Ignoring X11 error' $T/log)" = 20 ]; } || { CODE=1; echo 'FAIL: X errors not handled as planned' >>$T/log; }
    fi
    result "$WORDS" $CODE $T/log
    # A crashed host leaves the plugin's process, which sees that only after some seconds
    pkill -9 -f 'yabridge-host' || true
    rm -rf $T/run/yabridge-* /dev/shm/yabridge-*
}

ours() { # <case>
    case $1 in
    call:* | load:* | plain | all | audio | threads | two | making | reload | newframe | factory | context | adding | streams) run "$1" "$1" One ;;
    die:*) rm -f $T/once; run "$1" die One BRIDGE_DIE="${1#die:}" BRIDGE_DIE_ONCE="Z:$T/once" ;;
    state:combined) run "$1" "$1" One BRIDGE_COMBINED=1 ;;
    state:crash) run "$1" "$1" One BRIDGE_DIE=setState ;;
    state:*) run "$1" "$1" One ;;
    freeze:exit | freeze:process | freeze:beside) run "$1" "$1" One ;;
    freeze:first) LIMIT=200 run "$1" "$1" One ;;
    freeze:callback) LIMIT=200 run "$1" "$1" One BRIDGE_RESTART=1 ;;
    freeze:*) LIMIT=200 run "$1" "$1" One BRIDGE_FREEZE="${1#freeze:}" ;;
    slow:gui | slow:process | slow:callback | slow:stopped | slow:offline | slow:first) run "$1" "$1" One ;;
    slow:host) run "$1" "$1" One BRIDGE_RESTART=1 ;;
    slow:loading) run "$1" "$1" One BRIDGE_SLOW=setState ;;
    slow:asleep) run "$1" "$1" One BRIDGE_SLOW=getParamNormalized ;;
    slow:*) run "$1" "$1" One BRIDGE_SLOW="${1#slow:}" ;;
    noload*) LIMIT=60 run "$1" "$1" One ;;
    missing*) LIMIT=60 run "$1" "$1" Swap BRIDGE_BAD_DLL=$T/missing.vst3 BRIDGE_GOOD_DLL=$T/plugin.vst3 ;;
    closeresize) run "$1" "$1" One BRIDGE_RESIZE=1 ;;
    closeinside*) run "$1" "$1" One BRIDGE_RESIZE=2 ;;
    # Freed memory is filled, so that its use shows
    late:*) run "$1" "$1" One BRIDGE_LATE=1 MALLOC_PERTURB_=165 ;;
    eintr* | leftovers) run "$1" "$1" One ;;
    refused:callback) run "$1" "$1" One BRIDGE_STORM=1 ;;
    refused:*) run "$1" "$1" One ;;
    crash) run "$1" "$1" One BRIDGE_DIE=process BRIDGE_CRASH=1 ;;
    vblank) run "$1" plain One BRIDGE_VBLANK=1 ;;
    direct2d:*) run "$1" plain One BRIDGE_DIRECT2D="${1#direct2d:}" ;;
    noeditor) DIR=off; run "$1" "$1" One BRIDGE_NO_EDITOR=1; DIR=vst3 ;;
    sleep:awake)
        : >$T/bridge/awake/One.vst3
        run "$1" "$1" One BRIDGE_QUIET=1
        rm $T/bridge/awake/One.vst3
        ;;
    sleep:endless) run "$1" "$1" One BRIDGE_QUIET=1 BRIDGE_ENDLESS=1 ;;
    sleep:*) run "$1" "$1" One BRIDGE_QUIET=1 ;;
    storm) run "$1" storm One BRIDGE_STORM=1 ;;
    resize) run "$1" resize One BRIDGE_RESIZE=1 ;;
    child) run "$1" child One BRIDGE_CHILD=1 ;;
    xerror) run "$1" xerror One LD_PRELOAD=$T/xerror.so ;;
    esac
}
if [ $# -gt 0 ]; then
    ALL=$*
else
    ALL="plain noeditor vblank direct2d:early direct2d:late audio two threads all making storm resize child xerror reload"
    ALL="$ALL load:0 load:50 load:150 load:300 load:500 load:800 load:1200 load:1800"
    ALL="$ALL die:initialize die:ctrlInitialize die:create die:setActive die:process die:getState die:createView die:attached"
    for state in set read changed never two combined refused crash dead again; do ALL="$ALL state:$state"; done
    ALL="$ALL freeze:getParamNormalized freeze:removed freeze:terminate freeze:process freeze:exit freeze:setState freeze:module freeze:beside freeze:first freeze:callback"
    ALL="$ALL slow:setState slow:paused slow:asleep slow:gui slow:host slow:process slow:callback slow:stopped slow:loading slow:offline slow:first"
    ALL="$ALL noload noload:next missing missing:next factory context closeresize closeinside closeinside:second newframe late:view late:handler late:instance"
    ALL="$ALL eintr eintr:main eintr:unload leftovers adding refused:thread refused:callback refused:shm refused:grow refused:socket streams crash"
    for sleep in rest note held input turn calls play echo noise endless awake offline window two lost; do ALL="$ALL sleep:$sleep"; done
    for call in $($T/host list); do ALL="$ALL call:$call"; done
fi
for case in $ALL; do ours "$case"; done

for dir in plugins/*.vst3; do
    [ -d "$dir" ] || continue
    name=$(basename "$dir" .vst3)
    bundle "$dir/Contents/x86_64-win/$name.vst3" "$name"
    DIR=off
    for case in plain noeditor audio call:release two making state:read; do
        run "$name: $case" "$case" "$name" BRIDGE_NO_EDITOR=1
    done
    DIR=vst3
    run "$name: call:attached" call:attached "$name"
    # Dexed freezes two times, 60 s each
    LIMIT=200 run "$name: plain, editor" plain "$name"
done
echo "$BAD not ok"
[ "$BAD" = 0 ]
