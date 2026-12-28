#!/bin/bash
# push-screen against real hooks: hook.c plays Push3 with the hook in it, examples/hook_side.rs plays
# push-manager. Then Push3 starts again: on the same files, and on new ones as after an install. Needs Docker, no Push.
#   hook.sh HOOK.so...     default: the shipped one. Rust: make -C hacks/push-display rust
# Cargo's downloads stay in build/cargo of the folder it is called from.
set -euo pipefail

if [ "${1:-}" = --inside ]; then
    F="-O1 -Wall -Wextra -Wno-missing-field-initializers -Wno-unused-function -Wno-nonnull -fno-builtin"
    D=/data/push-hack/hacks/push-display
    mkdir -p /p /data/push-hack/logs $D
    # shellcheck disable=SC2086
    {
        gcc $F -shared -fPIC -o /p/libfakeusb.so fake_libusb.c
        gcc $F -shared -fPIC -o /p/libfakeasound.so fake_asound.c
        gcc $F -o /p/Push3 hook.c -Wl,--no-as-needed -L/p -lfakeusb -lfakeasound -Wl,-rpath,/p -ldl -lpthread
    }
    mkdir -p /dev/snd && mknod /dev/snd/seq c 116 1   # no driver. only its numbers count
    mkfifo /tmp/ask /tmp/answer
    exec 5<>/tmp/ask 6<>/tmp/answer
    bad=0
    for hook in hook*.so; do
        echo "-- $hook"
        rm -rf ${D:?}; mkdir $D
        ./hook_side $D <&5 >&6 &
        push3() { LD_PRELOAD=$PWD/$hook timeout -k 1 60 /p/Push3 "$1" || { echo "FAIL: $1: exit $?"; bad=1; }; }
        push3 first
        push3 restart
        rm -rf ${D:?}; mkdir $D
        push3 again
        kill $! 2>/dev/null || { echo "FAIL: hook_side has ended"; bad=1; }
        wait 2>/dev/null || true
    done
    [ $bad = 0 ] && echo PASS
    exit $bad
fi

ROOT=$(cd "$(dirname "$0")/../../.." && pwd)

[ $# -gt 0 ] || set -- "$ROOT/hacks/push-display/push_hook.so"
RUST=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
GCC=gcc:12-bullseye@sha256:5e1768ffd3230192358cfbde63443750f8f78f160a449d25007de9828c41976d
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
mkdir -p build/cargo "$TMP/w"
BOX_USER=root sh "$ROOT/scripts/box.sh" $RUST /w "$ROOT" \
    "Cargo.toml Cargo.lock crates hacks/push-catalog/daemon hacks/push-manager/daemon hacks/push-manager/window hacks/push-display/hook" \
    "--platform linux/amd64 --name push-screen-build-$$ -e RUSTUP_TOOLCHAIN=1.92.0 -e CARGO_HOME=/cargo -v $PWD/build/cargo:/cargo" \
    sh -ec 'cargo build --release --locked -p push-screen --example hook_side >&2; cat target/release/examples/hook_side' >"$TMP/w/hook_side"
chmod 755 "$TMP/w/hook_side"
cp "$ROOT"/hacks/push-display/test/compare/*.[ch] "$ROOT"/crates/push-screen/tests/hook.{c,sh} "$TMP/w"
n=0
for f in "$@"; do n=$((n + 1)); cp "$f" "$TMP/w/hook$n.so"; echo "hook$n.so: $f"; done
BOX_USER=root sh "$ROOT/scripts/box.sh" $GCC /w "$TMP/w" . \
    "--platform linux/amd64 --network none --name push-screen-hook-$$" bash hook.sh --inside
