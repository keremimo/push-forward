#!/bin/bash
# Compare two builds of the screen hook. Run: run.sh A.so B.so
# Same input to both, one container each. Exit 0: same. 1: first difference
# printed. 2: test could not run. Real /data, /dev, /opt never used.
set -u
IMAGE=gcc:12-bullseye@sha256:5e1768ffd3230192358cfbde63443750f8f78f160a449d25007de9828c41976d
HERE=$(cd "$(dirname "$0")" && pwd)

# --- inside a container ---

if [ "${1:-}" = --build ]; then   # sources in /src, result in /t
    set -e
    F="-O1 -Wall -Wextra -Wno-missing-field-initializers"
    cd /src
    gcc $F -shared -fPIC -o /t/libfakeusb.so fake_libusb.c
    gcc $F -shared -fPIC -o /t/libfakeasound.so fake_asound.c
    # no builtins: compiler must not remove a call the hook has to see
    gcc $F -Wno-nonnull -fno-builtin -o /t/Push3 driver.c -Wl,--no-as-needed -L/t -lfakeusb -lfakeasound -Wl,-rpath,/t -ldl -lpthread
    cp /t/Push3 /t/Push3x
    mkdir -p /t/bare /t/low
    cp /t/Push3 /t/low/push3   # own folder: Mac disk take push3 and Push3 as one name
    gcc $F -o /t/bare/Push3 bare.c -ldl
    gcc $F -o /t/launch launch.c
    gcc $F -o /t/compare compare.c
    exit 0
fi

if [ "${1:-}" = --inside ]; then   # tools in /t, hook in /hook.so. Result: tar on stdout
    exec 3>&1 1>&2
    set -e
    mkdir -p /dev/snd /opt/push3 /w /hook
    # Nodes without driver. Only their numbers count.
    mknod /dev/snd/seq c 116 1 || { echo "container refuses the node /dev/snd/seq"; exit 1; }
    mknod /dev/snd/controlC0 c 116 0
    mknod /dev/snd/timer c 116 33
    mknod /dev/other117 c 117 1
    mknod /dev/block116 b 116 1
    ln -s /proc/self/cwd/data /data
    ln -s /proc/self/cwd/files /opt/push3/lib
    ln -s /proc/self/cwd/tmplog /tmp/push-hook.log
    ln -s /proc/self/cwd/devlog /dev/log
    cp /hook.so /hook/push_hook.so
    chmod 755 /hook/push_hook.so
    /t/launch /w /t /hook/push_hook.so
    cd /w
    while read -r s; do
        cd "/w/$s"
        # Process number and addresses change each run. "(nil)" stay: it means something.
        for f in data/push-hack/logs/push-hook.log tmplog syslog; do
            [ -f "$f" ] || continue
            sed -E 's/pid=[0-9]+/pid=N/; s/(bulk|submit|shm|seq_input)=0x[0-9a-f]+/\1=ADDR/g' "$f" >/tmp/clean
            cat /tmp/clean >"$f"
        done
        L=data/push-hack/hacks/push-display/lights   # process number again, 4 bytes
        if [ "$(stat -c %s "$L" 2>/dev/null || echo 0)" -ge 12 ]; then
            printf NNNN | dd of="$L" bs=1 seek=8 conv=notrunc status=none
        fi
        find . -mindepth 1 ! -name rec ! -name script ! -name status ! -name list \
            \( -type d -printf '%y %m %U - %P\n' -o -printf '%y %m %U %s %P\n' \) | LC_ALL=C sort -k5 >/tmp/list
        mv /tmp/list list
    done </w/scenes
    # Exported names: same set
    mkdir /w/exports
    echo exports >>/w/scenes
    cd /w/exports
    nm -D --defined-only /hook/push_hook.so | awk '{ print $NF }' | LC_ALL=C sort >names.log
    echo 'f 644 0 0 names.log' >list
    cp /t/end.rec rec
    echo 'exit 0' >status
    chmod -R a+rX /w
    tar -C /w --exclude=script -cf - . >&3
    exit 0
fi

# --- on the computer ---

[ $# -eq 2 ] || { echo "Usage: run.sh A.so B.so"; exit 2; }
for f in "$1" "$2"; do [ -f "$f" ] || { echo "no such file: $f"; exit 2; }; done

TMP=$(mktemp -d)
NAME=hook-compare-$$
trap 'docker rm -f $NAME-t $NAME-a $NAME-b $NAME-c >/dev/null 2>&1; rm -rf "$TMP"' EXIT
trap 'exit 2' INT TERM
mkdir "$TMP/t" "$TMP/a" "$TMP/b" "$TMP/src"
# Containers see copies only: after an edit, a shared folder can show old file length for a moment.
cp "$HERE"/*.[ch] "$HERE/run.sh" "$TMP/src"
cp "$1" "$TMP/a.so" && cp "$2" "$TMP/b.so" || exit 2
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
echo "A: $1  sha256 $(sum "$TMP/a.so")"
echo "B: $2  sha256 $(sum "$TMP/b.so")"
SAME=no
if cmp -s "$TMP/a.so" "$TMP/b.so"; then SAME=same; echo "SAME FILE: this only checks the test itself"; fi

# Create first, start later: before anything runs, every container has a name to remove.
box() { local n=$1; shift; docker create --name "$NAME-$n" --rm --init --network none --platform linux/amd64 -v "$TMP/src":/src:ro "$@"; }

printf 'end\0\0\0\0\0\0\0\0\0\0\0\0\0' >"$TMP/t/end.rec"
{
    box t --user "$(id -u):$(id -g)" -v "$TMP/t":/t $IMAGE bash /src/run.sh --build &&
    box a -v "$TMP/t":/t:ro -v "$TMP/a.so":/hook.so:ro $IMAGE bash /src/run.sh --inside &&
    box b -v "$TMP/t":/t:ro -v "$TMP/b.so":/hook.so:ro $IMAGE bash /src/run.sh --inside &&
    box c --user "$(id -u):$(id -g)" -v "$TMP":/r:ro $IMAGE /r/t/compare /r/a /r/b $SAME
} >/dev/null || { echo "no container"; exit 2; }
docker start -a $NAME-t || { echo "test does not build"; exit 2; }

one() { docker start -a "$NAME-$1" >"$TMP/$1.tar" && tar -C "$TMP/$1" -xf "$TMP/$1.tar"; }
one a & PA=$!
one b & PB=$!
BAD=0
wait $PA || BAD=1
wait $PB || BAD=1
[ $BAD = 0 ] || { echo "test could not run"; exit 2; }
[ -z "${KEEP:-}" ] || cp -R "$TMP/." "$KEEP"

docker start -a $NAME-c
