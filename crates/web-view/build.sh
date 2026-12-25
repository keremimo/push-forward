#!/usr/bin/env bash
# Build web-view.dll, the library for Windows plugins that show a web page. Needs Docker, no Rust.
#   crates/web-view/build.sh OUT     the file. The same sources give the same bytes
# Two steps, both without the network after their images are there: Rust makes the code, and the image of
# bridge/ has the linker for Windows.
set -euo pipefail
[ $# -eq 1 ] || { sed -n '3s/^# *//p' "$0" >&2; exit 2; }
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
TARGET=x86_64-pc-windows-gnu
WORK=$(mktemp -d)
trap 'rm -rf "$WORK" "$1.new"' EXIT
docker build -q --platform linux/amd64 -t bridge-box - <"$ROOT/bridge/Dockerfile" >&2
FILES="Cargo.toml Cargo.lock src web-view.def version.rc"
BOX_USER=root sh "$ROOT/scripts/box.sh" "$IMAGE" /w "$HERE" "$FILES" \
    "--platform linux/amd64 -e RUSTUP_TOOLCHAIN=1.92.0" sh -ec "
    rustup target add $TARGET >&2
    cargo rustc --locked --release --target $TARGET --crate-type staticlib >&2
    cat target/$TARGET/release/libweb_view.a" >"$WORK/libweb_view.a"
cp "$HERE/web-view.def" "$HERE/version.rc" "$WORK/"
BOX_USER=root sh "$ROOT/scripts/box.sh" bridge-box /w "$WORK" "libweb_view.a web-view.def version.rc" \
    "--platform linux/amd64 --network none" sh -ec "
    x86_64-w64-mingw32-windres version.rc -O coff -o version.o
    x86_64-w64-mingw32-gcc-posix -shared -s -static -Wl,--no-insert-timestamp -o web-view.dll web-view.def version.o libweb_view.a \
        -lole32 -lshlwapi -lshell32 -luser32 -lws2_32 -luserenv -lntdll -lbcrypt >&2
    cat web-view.dll" >"$1.new"
mv "$1.new" "$1"
