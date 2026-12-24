#!/usr/bin/env bash
# fetch.sh OUT: get the sources in sources.txt (folder, address, commit, SHA-256 of the tar) into
# OUT/<name>.tar. Git checks the commit, we check the tar. Never unpacked here: a Mac's disk does
# not know big from small letters. A "-" in place of the SHA-256 prints it and stops at the end.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$1"
OUT=$(cd "$1" && pwd)
MISSING=
while read -r path url commit sum; do
    tar=$OUT/${path//\//_}.tar
    [ ! -e "$tar" ] || [ "$(shasum -a 256 <"$tar" | cut -d' ' -f1)" != "$sum" ] || continue
    git=$(mktemp -d)
    git -C "$git" init -q --bare
    git -C "$git" fetch -q --depth 1 "$url" "$commit"
    git -C "$git" -c core.autocrlf=false archive --format=tar --prefix="$path/" -o "$tar.new" "$commit"
    rm -rf "$git"
    got=$(shasum -a 256 <"$tar.new" | cut -d' ' -f1)
    if [ "$sum" = - ]; then
        echo "$path $got"
        MISSING=1
    elif [ "$got" != "$sum" ]; then
        rm "$tar.new"
        echo "$path: wrong SHA-256 $got" >&2
        exit 1
    fi
    mv "$tar.new" "$tar"
done <"$HERE/sources.txt"
[ -z "$MISSING" ]
