#!/usr/bin/env bash
# Build plugin-link.so for the Push (x86_64 Linux, glibc 2.31 at most). Needs Docker, no Rust.
#   crates/plugin-link/build.sh OUT     the file
#   crates/plugin-link/build.sh --test  its tests, in the same place
# Cargo's downloads stay in crates/plugin-link/build.
set -euo pipefail
[ $# -eq 1 ] || { sed -n '3,4s/^# *//p' "$0" >&2; exit 2; }
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
CACHE=$ROOT/crates/plugin-link/build
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
SRC="Cargo.toml Cargo.lock crates hacks/push-catalog/daemon hacks/push-display/hook hacks/push-manager/daemon hacks/push-manager/window"
mkdir -p "$CACHE"
in_box() {
    BOX_USER=root sh "$ROOT/scripts/box.sh" "$IMAGE" /w "$ROOT" "$SRC" \
        "--platform linux/amd64 -e RUSTUP_TOOLCHAIN=1.92.0 -e CARGO_HOME=/cargo -v $CACHE:/cargo" sh -ec "$1"
}
if [ "$1" = --test ]; then
    in_box "cargo test --locked -p plugin-link"
else
    trap 'rm -f "$1.new"' EXIT
    in_box "cargo build --profile service --locked -p plugin-link >&2; cat target/service/libplugin_link.so" >"$1.new"
    chmod 755 "$1.new"
    mv "$1.new" "$1"
fi
