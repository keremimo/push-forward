#!/bin/sh
# inside.sh plain|patched: build yabridge in the build image, from the files that build.sh sent. The
# result goes to stdout as tar, all words to stderr.
set -eu
exec 3>&1 1>&2
KIND=$1
export HOME=/tmp SOURCE_DATE_EPOCH=0
mkdir src
tar -xf sources/yabridge.tar -C src
cd src/yabridge
for tar in ../../sources/*.tar; do
    [ "$tar" = ../../sources/yabridge.tar ] || tar -xf "$tar" -C subprojects
done
for sub in asio bitsery function2 ghc_filesystem; do cp -R "subprojects/packagefiles/$sub/." "subprojects/$sub/"; done
if [ "$KIND" = patched ]; then
    for patch in ../../patches/*.patch; do git apply "$patch"; done
fi
# As yabridge's own release, but no VST2-only or 32-bit extras. No download: all is here.
# NDEBUG: a failed check must not end Live. Not for plain 5.1.1: some of its checks do real work.
NDEBUG=false
[ "$KIND" != patched ] || NDEBUG=true
meson setup build --buildtype=release -Db_ndebug=$NDEBUG --cross-file=cross-wine.conf --unity=on --unity-size=10000 \
    --wrap-mode=nodownload -Dbitbridge=false -Dclap=false
ninja -C build
cd build
mkdir -p yabridge
cp libyabridge-vst3.so libyabridge-chainloader-vst3.so yabridge-host.exe yabridge-host.exe.so yabridge/
strip yabridge/libyabridge-vst3.so yabridge/libyabridge-chainloader-vst3.so yabridge/yabridge-host.exe.so
cp ../COPYING yabridge/
sha256sum yabridge/*
tar --sort=name --owner=0 --group=0 --mtime=@0 -cf - yabridge >&3
