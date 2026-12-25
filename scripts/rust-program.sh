#!/usr/bin/env bash
# Build a program of the workspace for the Push: static, x86_64 Linux. Needs Docker, no Rust.
#
#   scripts/rust-program.sh PACKAGE OUT      the program, into the file OUT
#   scripts/rust-program.sh --test PACKAGE   its tests, in the same place
#   scripts/rust-program.sh --clippy PACKAGE clippy there, for what only builds on Linux
#
# PUSH_HACK_VERSION, _NAME, _SLUG, _UPDATE_URL, _CATALOG_URL, _BRIDGE_URL, _HOME_URL, _HELP_URL and _RELEASE_KEYS go into the program (the
# Makefiles set them).
# BOX_OPTIONS: more options for docker run, in all three. TEST_ARGS: for cargo test, only --test.
# NATIVE=1: its tests on this computer's own processor, for tests that Rosetta stops (only --test).
# Cargo's downloads stay in build/cargo of the folder it is called from.
set -euo pipefail

# Same image as hacks/push-display/Makefile
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
TARGET=x86_64-unknown-linux-musl
PLATFORM=linux/amd64
if [ -n "${NATIVE:-}" ] && [ "${1:-}" = --test ] && [ "$(docker version --format '{{.Server.Arch}}')" = arm64 ]; then
    TARGET=aarch64-unknown-linux-musl
    PLATFORM=linux/arm64
fi
# All members, cargo reads them all
SRC=(Cargo.toml Cargo.lock crates hacks/push-display/hook hacks/push-catalog/daemon hacks/push-catalog/src/index.html
    hacks/push-manager/daemon hacks/push-manager/hack.json hacks/push-manager/src/ui hacks/push-manager/window
    # built into push-manager, see helpers.rs
    hacks/push-manager/src/plugins/helper/{formats,unpack,plugin_job}.py hacks/push-manager/src/pluginracks/plugin_info.py
    core/livedevice/templates/vst3-instrument.adg.xml LICENSE THIRD-PARTY.txt
    # the same, see setup/place.rs
    lib/service.initd.in lib/links-out.sh lib/originals-out.sh releasemeta.json hacks/push-display/service.initd hacks/push-display/known-os hacks/push-display/hack.json hacks/push-catalog/hack.json
    # only tests read them
    hacks/push-display/start-guard hacks/push-manager/src/plugins/recipes.json)

[ $# -eq 2 ] || { sed -n '4,6s/^# *//p' "$0" >&2; exit 2; }
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CACHE=$PWD/build/cargo
mkdir -p "$CACHE"

# Sources in as tar, result out on stdout: a shared folder can show an old state for a moment.
# /small: a disk that tests can fill.
# Same for /cargo: right after rm -r build it can be missing, so wait until it can be written.
# RUSTUP_TOOLCHAIN: no download because of rust-toolchain.toml.
in_box() { # <commands>
    # shellcheck disable=SC2086
    tar -C "$ROOT" --no-xattrs -cf - "${SRC[@]}" | docker run --rm -i --platform "$PLATFORM" ${BOX_OPTIONS:-} \
        -e RUSTUP_TOOLCHAIN=1.92.0 -e CARGO_HOME=/cargo -e CC_x86_64_unknown_linux_musl=gcc -e CC_aarch64_unknown_linux_musl=gcc \
        --tmpfs /small:size=64m,exec,mode=1777 \
        -e PUSH_HACK_VERSION -e PUSH_HACK_NAME -e PUSH_HACK_SLUG -e PUSH_HACK_UPDATE_URL \
        -e PUSH_HACK_CATALOG_URL -e PUSH_HACK_BRIDGE_URL -e PUSH_HACK_HOME_URL -e PUSH_HACK_HELP_URL -e PUSH_HACK_RELEASE_KEYS -v "$CACHE":/cargo "$IMAGE" \
        sh -ec "for i in 1 2 3 4 5; do touch /cargo/.new && break; sleep 1; done
            mkdir /w; cd /w; tar -xf -; rustup target add $TARGET >&2; $1"
}

if [ "$1" = --test ]; then
    in_box "cargo test --locked -p $2 --target $TARGET ${TEST_ARGS:-}"
elif [ "$1" = --clippy ]; then
    in_box "rustup component add clippy >&2; cargo clippy --locked -p $2 --all-targets --target $TARGET -- -D warnings"
else
    OUT=$2 # in the trap, $2 can be the one of in_box
    trap 'rm -f "$OUT.new"' EXIT
    FIRST=
    if [ "$1" = push-manager ]; then
        # Built into it, see daemon/build.rs. glibc: it loads plugins. This image has 2.31, the Push 2.35
        FIRST="cargo build --profile service --locked -p plugin-window --target x86_64-unknown-linux-gnu >&2
            export PLUGIN_WINDOW=/w/target/x86_64-unknown-linux-gnu/service/plugin-window;"
    fi
    in_box "$FIRST cargo build --profile service --locked -p $1 --target $TARGET >&2; cat target/$TARGET/service/$1" >"$2.new"
    chmod 755 "$2.new"
    mv "$2.new" "$2"
fi
