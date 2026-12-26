#!/bin/sh
# The search for a plugin's presets, in a box: no file of the Push can change in here, only OUT.
# A wrong click on Save or Delete in the plugin's window does nothing.
#
#   unshare -m sh box.sh WINDOW_PROGRAM XVNC_FOLDER BUNDLE OUT MOST LIMIT [KIND]
#
# As root. The plugin and its screen run as user ableton. dash and BusyBox sh.
# Exit 0: the search ran, see OUT/names. 3: the box could not be closed, nothing was started.
ours=$1 xvnc=$2 bundle=$3 out=$4 most=$5 limit=$6 kind=${7:-}
screen=77

closed() { echo "box: $1" >&2; exit 3; }

mount --make-rprivate / || closed "no mounts of our own"
# OUT gets a mount of its own, so it stays open when the disk around it closes
mount --bind "$out" "$out" || closed "$out"
# what is no file on a disk stays: programs need /dev and /proc
awk '$3 != "proc" && $3 != "sysfs" && $3 != "devtmpfs" && $3 != "devpts" && $3 !~ /^cgroup/ { print $2 }' /proc/mounts |
    sort -u >/dev/.push-hack-box.$$ || closed "list of mounts"
while read -r at; do
    [ "$at" = "$out" ] && continue
    mount -o remount,ro,bind "$at" || { rm -f /dev/.push-hack-box.$$; closed "$at stays open"; }
done </dev/.push-hack-box.$$
rm -f /dev/.push-hack-box.$$
# an empty /tmp that only we see: for the screen's socket
mount -t tmpfs -o size=64m,mode=1777 tmpfs /tmp || closed "/tmp"
# the proof: the user's files cannot be written now
for at in /data /data/Music "$bundle"; do
    [ -e "$at" ] || continue
    if touch "$at/.push-hack-box" 2>/dev/null; then
        rm -f "$at/.push-hack-box"
        closed "$at can still be written"
    fi
done

mkdir -p /tmp/.X11-unix /tmp/run && chmod 1777 /tmp/.X11-unix || closed "/tmp"
user=$(id -u ableton) group=$(id -g ableton) || closed "no user ableton"
chown "$user" /tmp/run
as="setpriv --reuid $user --regid $group --clear-groups"

export HOME=/data USER=ableton LOGNAME=ableton DISPLAY=:$screen LP_NUM_THREADS=1
export LIBGL_DRIVERS_PATH=/usr/lib/dri:$xvnc GBM_DRIVERS_PATH=/usr/lib/dri
node=
[ -c /dev/dri/renderD128 ] && [ -d /usr/lib/dri ] && node="-rendernode /dev/dri/renderD128"
cd /
# -ac: no key. The socket is in our own /tmp, and the screen listens nowhere else
# shellcheck disable=SC2086
LD_LIBRARY_PATH=$xvnc/lib $as "$ours" --run "$xvnc/Xvnc" :$screen -ac -noreset -geometry 1600x1200 -depth 24 \
    -rfbport -1 -rfbunixpath /tmp/run/vnc.sock -SecurityTypes None -nolisten tcp -nolisten local \
    $node -xkbdir /usr/share/X11/xkb -dumbSched >/tmp/run/screen.log 2>&1 &
x=$!
n=0
until [ -S /tmp/.X11-unix/X$screen ]; do
    n=$((n + 1))
    if [ $n -gt 100 ] || ! kill -0 $x 2>/dev/null; then
        tail -n 3 /tmp/run/screen.log >&2
        kill $x 2>/dev/null
        echo "box: no screen" >&2
        exit 1
    fi
    sleep 0.1
done

# shellcheck disable=SC2086
$as "$ours" "$bundle" --presets "$out" --most "$most" --limit "$limit" ${kind:+--kind "$kind"} </dev/null
code=$?
kill $x 2>/dev/null
wait $x 2>/dev/null
exit $code
