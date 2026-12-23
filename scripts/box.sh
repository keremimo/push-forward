#!/bin/sh
# box.sh IMAGE WHERE FOLDER PATHS OPTIONS COMMAND...: run COMMAND in a new container of IMAGE, in
# the folder WHERE, on a copy of PATHS in FOLDER. PATHS and OPTIONS (for docker run) are one
# argument each. PATHS "installer": what install.sh needs, FOLDER is the repo.
# Sent as tar, never mounted: a mounted folder shows old state for a moment after a change on a
# Mac, also new text cut at the old length. A test could say ok to old files.
# Files belong to root, COMMAND runs as nobody: it cannot change them.
set -eu
IMAGE=$1 WHERE=$2 FOLDER=$3 PATHS=$4 OPTIONS=$5
shift 5
if [ "$PATHS" = installer ]; then
    PATHS="lib scripts remote-script brand.env releasemeta.json VERSION hacks"
fi
# File first and no pipe: else nobody sees that tar failed
TAR=$(mktemp)
trap 'rm -f "$TAR"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
# Out: big, not needed, and others write there
# shellcheck disable=SC2086
COPYFILE_DISABLE=1 tar -C "$FOLDER" --no-xattrs --exclude='hacks/*/build' --exclude=hacks/push-display/hook \
    --exclude=hacks/push-catalog/daemon --exclude=__pycache__ -cf "$TAR" $PATHS
# shellcheck disable=SC2086
docker run --rm -i --init $OPTIONS "$IMAGE" sh -euc '
    mkdir -p "$1"
    tar -xof - -C "$1"
    cd "$1"
    shift
    if command -v setuidgid >/dev/null; then # busybox: its setpriv is a small one
        exec setuidgid nobody "$@" </dev/null
    fi
    exec setpriv --reuid=65534 --regid=65534 --clear-groups "$@" </dev/null
' box "$WHERE" "$@" <"$TAR"
