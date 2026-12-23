#!/bin/sh
# box.sh IMAGE WHERE FOLDER PATHS OPTIONS COMMAND...: run COMMAND in a new container of IMAGE, in
# the folder WHERE, on a copy of PATHS in FOLDER. PATHS and OPTIONS (for docker run) are one
# argument each. PATHS "installer": what install.sh needs, FOLDER is the repo. More PATHS can follow.
# Sent as tar, never mounted: a mounted folder shows old state for a moment after a change on a
# Mac, also new text cut at the old length. A test could say ok to old files.
# Files belong to root, COMMAND runs as nobody: it cannot change them. BOX_USER=root: as root, for
# builds. Old build output (.build) never goes in.
set -eu
IMAGE=$1 WHERE=$2 FOLDER=$3 PATHS=$4 OPTIONS=$5
shift 5
OUT=
if [ "${PATHS%% *}" = installer ]; then
    PATHS="lib scripts remote-script brand.env releasemeta.json VERSION hacks ${PATHS#installer}"
    # Big, not needed, and others write there
    OUT="--exclude=hacks/*/build --exclude=hacks/push-display/hook --exclude=hacks/push-catalog/daemon"
fi
# File first and no pipe: else nobody sees that tar failed
TAR=$(mktemp)
trap 'rm -f "$TAR"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
set -f # no file names for the * in OUT
# shellcheck disable=SC2086
COPYFILE_DISABLE=1 tar -C "$FOLDER" --no-xattrs $OUT --exclude=__pycache__ --exclude=.build -cf "$TAR" $PATHS
# shellcheck disable=SC2086
docker run --rm -i --init $OPTIONS "$IMAGE" sh -euc '
    mkdir -p "$1"
    tar -xof - -C "$1"
    cd "$1"
    BOX_USER=$2
    shift 2
    [ "$BOX_USER" != root ] || exec "$@" </dev/null
    if command -v setuidgid >/dev/null; then # busybox: its setpriv is a small one
        exec setuidgid nobody "$@" </dev/null
    fi
    exec setpriv --reuid=65534 --regid=65534 --clear-groups "$@" </dev/null
' box "$WHERE" "${BOX_USER:-nobody}" "$@" <"$TAR"
