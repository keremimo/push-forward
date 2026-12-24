#!/bin/bash
# The way back from the Rust part to Go. Run: back.sh [--only GROUP] [PROGRAM]
# Each row of "The way back, tested" in plans/2026-12-23-rust-push-manager-files.md, with the
# finished program (default: the one here). What goes wrong is done to it: files, kills, a kernel
# without memfd, and builds of the same Go code with another part inside. Updates are bench
# releases, signed with the test key, from the updater to its own helper.
# Exit 0: all as in the table. 1: not. 2: could not run. Docker, Go, python3. JOBS: containers at
# the same time (default 2). In containers only: it kills, mounts and writes to /etc.
set -u
IMAGE=rust:1.92.0-bullseye@sha256:c6d501c039204c21e9fa374f234bd41bdc8b36cfd455a407ef145d9bef19f2b7
HERE=$(cd "$(dirname "$0")" && pwd)
REPO=$(cd "$HERE/../../.." && pwd)
BEFORE=2a5126d # last commit whose push-manager has no Rust part
OLDER=8b57ba1  # last commit whose push-manager starts Live without a guard
GROUPS_ALL="go-parts kill five never list ends hang memfd service stuck frozen updates live owners turns"

ASKED=$GROUPS_ALL
if [ "${1:-}" = --only ]; then
    case " $GROUPS_ALL " in *" ${2:-none} "*) ASKED=$2; shift 2 ;; *) echo "groups: $GROUPS_ALL"; exit 2 ;; esac
fi
PROGRAM=${1:-$HERE/../push-manager}
[ $# -le 1 ] && [ -f "$PROGRAM" ] || { sed -n '2,8s/^# *//p' "$0"; exit 2; }
export TMP NAME IMAGE
TMP=$(mktemp -d) || exit 2
NAME=manager-back-$$
WORK=
end() {
    touch "$TMP/stop"
    for g in $ASKED; do docker rm -f "$NAME-$g"; done >/dev/null 2>&1
    [ -z "$WORK" ] || wait "$WORK" 2>/dev/null
    for g in $ASKED libc; do docker rm -f "$NAME-$g"; done >/dev/null 2>&1
    rm -rf "$TMP"
}
trap end EXIT
trap 'exit 2' INT TERM
fail() { echo "test could not run: $*"; exit 2; }

mkdir "$TMP/out" "$TMP/box" "$TMP/box/test" "$TMP/now" "$TMP/part"
cp "$HERE"/back.py "$HERE"/compare/*.py "$TMP/box/test" && cp "$HERE/compare/recipes.json" "$TMP/box/test" && cp "$PROGRAM" "$TMP/box/push-manager" &&
    cp "$REPO/scripts/box.sh" "$TMP" && chmod 755 "$TMP/box/push-manager" || exit 2
# Only the committed files, as they are now
(cd "$REPO" && git ls-files -z | COPYFILE_DISABLE=1 tar --null --no-xattrs -T - -cf -) | tar -xf - -C "$TMP/now" || fail "copy of the repo"

# Parts that go wrong from the first moment. Never Rust: the Go half must bear anything
cat >"$TMP/part/main.go" <<'EOF'
package main

import (
	"os"
	"syscall"
)

var how string

func main() {
	switch how {
	case "ends":
		os.Exit(1) // 3 would say: the one before still runs
	case "list":
		_, _ = syscall.Write(0, []byte(`{"ready":["files"]}`))
	} // never: says nothing
	b := make([]byte, 64<<10)
	for {
		if n, err := syscall.Read(0, b); n <= 0 && err != syscall.EINTR {
			return
		}
	}
}
EOF
other_part() { # <folder of a repo> <how>
    (cd "$TMP/part" && CGO_ENABLED=0 GOOS=linux GOARCH=amd64 GOTOOLCHAIN=go$(cat "$REPO/.go-version") \
        go build -trimpath -ldflags "-s -w -X main.how=$2" -o "$1/hacks/push-manager/src/rustpart/program" main.go)
}
for how in never list ends; do
    case " $ASKED " in *" $how "*) ;; *) continue ;; esac
    { other_part "$TMP/now" $how && make -C "$TMP/now/hacks/push-manager"; } >"$TMP/log" 2>&1 &&
        cp "$TMP/now/hacks/push-manager/push-manager" "$TMP/box/$how" || { cat "$TMP/log"; fail "build with a part that is \"$how\""; }
done

. "$HERE/compare/push.sh"
case " $ASKED " in *" live "*|*" owners "*|*" turns "*)
    push_files "$REPO" "$TMP/box" "$NAME-libc" || fail "files for the made-up Push"
    git -C "$REPO" show "$OLDER:hacks/push-manager/push-manager" >"$TMP/box/older" && chmod 755 "$TMP/box/older" &&
        git -C "$REPO" show "$OLDER:hacks/push-manager/src/plugins/recipes.json" >"$TMP/box/older-recipes.json" || fail "the program of $OLDER" ;;
esac

case " $ASKED " in *" updates "*|*" turns "*)
    git -C "$REPO" cat-file -e "$BEFORE^{commit}" 2>/dev/null || fail "no commit $BEFORE here"
    K=$REPO/hacks/push-manager/src/update/testdata/sign/test-only-release
    PUSH_HACK_UPDATE_URL=http://127.0.0.1:8099/releases.json PUSH_HACK_RELEASE_KEYS=$(sed -n 2p "$K.pub")
    export PUSH_HACK_UPDATE_URL PUSH_HACK_RELEASE_KEYS
    (cd "$REPO/hacks/push-manager/src" && go build -o "$TMP/sign" "$REPO/scripts/test/minisign_standin.go") || fail "signing"
    release() { # <version> <folder of a repo>
        echo "release $1"
        (cd "$2" && PUSH_HACK_VERSION=$1 bash scripts/package-release.sh &&
            "$TMP/sign" -S -s "$K.key" -m dist/manifest.json -x dist/manifest.json.B633F52318D5418D.minisig) >"$TMP/log" 2>&1 &&
            mkdir -p "$TMP/box/releases" && mv "$2/dist" "$TMP/box/releases/$1" || { tail -20 "$TMP/log"; fail "release $1"; }
    }
    mkdir "$TMP/before" && git -C "$REPO" archive "$BEFORE" | tar -xf - -C "$TMP/before" || fail "commit $BEFORE"
    rm -rf "$TMP/now" && mkdir "$TMP/now" && (cd "$REPO" && git ls-files -z | COPYFILE_DISABLE=1 tar --null --no-xattrs -T - -cf -) | tar -xf - -C "$TMP/now" || exit 2
    release 9.0.1-bench "$TMP/before"  # without the Rust part
    release 9.0.2-bench "$TMP/now"     # with it
    other_part "$TMP/now" ends || fail "part that ends"
    release 9.0.3-bench "$TMP/now"     # with one that ends at once
    release 9.0.4-bench "$TMP/before"  # and back
    unset PUSH_HACK_UPDATE_URL PUSH_HACK_RELEASE_KEYS
    # Service scripts as install.sh makes them
    for id in push-manager push-catalog; do
        (cd "$REPO" && PUSH_HACK_REMOTE_DIR=/data/push-hack && . lib/common.sh &&
            D=$PUSH_HACK_REMOTE_DIR/hacks/$id && F=$(generate_initd_script $id "$D/$id" "$D/hack.json" "$PUSH_HACK_REMOTE_DIR/logs/$id.log") &&
            mv "$F" "$TMP/box/$id.initd") || fail "service script"
    done ;;
esac
(cd "$REPO" && PUSH_HACK_REMOTE_DIR=/data/push-hack && . lib/common.sh && D=/data/push-hack/hacks/push-manager &&
    mv "$(generate_initd_script push-manager $D/push-manager $D/hack.json /data/push-hack/logs/push-manager.log)" "$TMP/box/push-manager.initd") || fail "service script"

# A kernel that refuses memfd_create, all else as always
cat >"$TMP/no-memfd.json" <<'EOF'
{"defaultAction": "SCMP_ACT_ALLOW", "syscalls": [{"names": ["memfd_create"], "action": "SCMP_ACT_ERRNO", "errnoRet": 1}]}
EOF
cat >"$TMP/one" <<'EOF'
[ ! -e "$TMP/stop" ] || exit 1
BOX=manager-compare-1-back   # name that the helpers of the comparison test ask for
MORE=; [ "$1" != memfd ] || MORE="--security-opt seccomp=$TMP/no-memfd.json"
[ "$1" != frozen ] || MORE="--device /dev/fuse"
BOX_USER=root sh "$TMP/box.sh" "$IMAGE" /box "$TMP/box" . \
    "--ulimit fsize=2411724800:-1 --name $NAME-$1 --hostname $BOX -e MANAGER_COMPARE_BOX=$BOX --memory 3g --network none --platform linux/amd64 --cap-add SYS_ADMIN --security-opt apparmor=unconfined $MORE" \
    timeout 7200 python3 -B /box/test/back.py "$1" >"$TMP/out/$1" 2>&1
echo "exit $?" >>"$TMP/out/$1"
EOF
printf '%s\n' $ASKED | xargs -P "${JOBS:-2}" -n 1 sh "$TMP/one" &
WORK=$!
wait $WORK
WORK=
CODE=0
for g in $ASKED; do
    echo "== $g"
    cat "$TMP/out/$g" || CODE=2
    grep -qx "exit 0" "$TMP/out/$g" 2>/dev/null || CODE=1
done
[ $CODE = 0 ] && echo "PASS: $(cat "$TMP"/out/* | grep -c '^ok  ') checks" || echo "FAIL"
exit $CODE
