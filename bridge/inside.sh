#!/bin/sh
# inside.sh plain|patched: build yabridge in the build image, from the files that build.sh sent. The
# result goes to stdout as tar, all words to stderr.
set -eu
exec 3>&1 1>&2
KIND=$1
export HOME=/tmp SOURCE_DATE_EPOCH=0
. ./brand.env
mkdir src
tar -xf sources/yabridge.tar -C src
cd src/yabridge
for tar in ../../sources/*.tar; do
    [ "$tar" = ../../sources/yabridge.tar ] || tar -xf "$tar" -C subprojects
done
for sub in asio bitsery function2 ghc_filesystem; do cp -R "subprojects/packagefiles/$sub/." "subprojects/$sub/"; done
if [ "$KIND" = patched ]; then
    for patch in ../../patches/*.patch; do git apply "$patch"; done
    # The patches count the version up under the inner name. The programs show the name of brand.env
    sed -i "s|^\(  version : '.*\)-push-hack-\([0-9]*',\)\$|\1-$SLUG-\2|" meson.build
    grep -q "^  version : '.*-$SLUG-[0-9]*',\$" meson.build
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
# Licenses of all that is built in. COPYING is only yabridge's own.
notice() { printf '\n======== %s ========\n\n' "$1"; tr -d '\r' <"$2"; }
{
    echo 'These programs contain parts of the projects below. Each has its own license.'
    notice 'asio' ../subprojects/asio/asio/LICENSE_1_0.txt
    notice 'bitsery' ../subprojects/bitsery/LICENSE
    notice 'function2' ../subprojects/function2/LICENSE.txt
    notice 'ghc::filesystem' ../subprojects/ghc_filesystem/LICENSE
    notice 'toml++' ../subprojects/tomlplusplus/LICENSE
    notice 'VST 3 SDK, used under the GPL version 3 (see COPYING)' ../subprojects/vst3/pluginterfaces/LICENSE.txt
    notice 'VST 3 SDK, base' ../subprojects/vst3/base/LICENSE.txt
    notice 'VST 3 SDK, public.sdk' ../subprojects/vst3/public.sdk/LICENSE.txt
    notice 'Wine (startup code in yabridge-host.exe.so), LGPL version 2.1 or later' /usr/share/common-licenses/LGPL-2.1
    notice 'LLVM (SmallVector), Apache License 2.0 with LLVM exceptions' /usr/share/common-licenses/Apache-2.0
    cat <<'END'

---- LLVM Exceptions to the Apache 2.0 License ----

As an exception, if, as a result of your compiling your source code, portions
of this Software are embedded into an Object form of such source code, you
may redistribute such embedded portions in such Object form without complying
with the conditions of Sections 4(a), 4(b) and 4(d) of the License.

In addition, if you combine or link compiled forms of this Software with
software that is licensed under the GPLv2 ("Combined Software") and if a
court of competent jurisdiction determines that the patent provision (Section
3), the indemnity provision (Section 9) or other Section of the License
conflicts with the conditions of the GPLv2, you may retroactively and
prospectively choose to deem waived or otherwise exclude such Section(s) of
the License, but only in their entirety and only with respect to the Combined
Software.
END
} >yabridge/NOTICES
if [ "$KIND" = patched ]; then
    {
        echo "This is not the original yabridge. It is yabridge by Robbert van der Helm, the commit below (after 5.1.1), changed by the"
        echo "$NAME project from 24 December 2026 on. Version: $(sed -n "s/^  version : '\(.*\)',/\1/p" ../meson.build)"
        echo
        echo "Changes:"
        for patch in ../../../patches/*.patch; do echo "- $(sed '/^$/,$d' "$patch" | tr '\n' ' ' | sed 's/ $//')"; done
        echo
        echo "License: GNU General Public License, version 3 or later, see COPYING. Parts by others: NOTICES."
        echo "Who gives you these programs must also offer you the source: the sources below, and the folder"
        echo "bridge of $NAME${HOME_URL:+ ($HOME_URL)} with the patches and the build scripts."
        echo
        cut -d' ' -f1-3 ../../../sources.txt
    } >yabridge/CHANGES
fi
sha256sum yabridge/*
tar --sort=name --owner=0 --group=0 --mtime=@0 -cf - yabridge >&3
