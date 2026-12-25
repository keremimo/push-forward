#!/bin/bash
# Dress rehearsal of a release with the real programs, on a made-up Push in a container: the original,
# ours over it, updates over https (good, not signed, changed, older, broken), back, and uninstall.
# Then a new Push with push-manager -setup, as the installer app does it.
# Not in make test-all: it needs two bench builds, some minutes each. Before a release.
#
# Run: scripts/test/rehearse_test.sh FOLDER [setup] (Docker, Go; four minutes, only the last part: two). In FOLDER:
#   1, 2      copies of the repo with VERSION 1.0.0-beta.1-bench and 1.0.0-beta.2-bench, each after
#             PUSH_HACK_UPDATE_URL=https://updates.test:8443/releases PUSH_HACK_RELEASE_KEYS=<line 2 of good.pub> \
#             PUSH_HACK_VERSION=<VERSION> scripts/package-release.sh
#   keys/     good.key, good.pub and other.key, other.pub, made with minisign_standin.go -G -E -W
ORIGINAL=5bf2ce2957c84a718139da2cc113d3b8b79f18b0
if [ "${1:-}" != inside ]; then
    set -euo pipefail
    F=$(cd "$1" && pwd)
    cd "$(dirname "$0")/../.."
    T=$(mktemp -d)
    trap 'rm -rf "${T:?}"' EXIT
    mkdir "$T/original" "$T/standin" "$T/keys"
    git archive "$ORIGINAL" lib scripts remote-script releasemeta.json VERSION hacks | tar -xf - -C "$T/original"
    for N in 1 2; do
        mkdir "$T/$N"
        (cd "$F/$N" && COPYFILE_DISABLE=1 tar --exclude=build --exclude=hook --exclude=daemon -cf - lib scripts remote-script brand.env \
            releasemeta.json VERSION hacks dist) | tar -xf - -C "$T/$N"
    done
    cp "$F"/keys/* "$T/keys"
    cp scripts/test/rehearse_test.sh scripts/test/push_stub.sh "$T"
    cp scripts/test/minisign_standin.go "$T/standin/main.go"
    for S in mod sum; do cp scripts/test/minisign_standin.$S "$T/standin/go.$S"; done
    (cd "$T/standin" && CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -o "$T/minisign" .)
    COPYFILE_DISABLE=1 tar -C "$T" --exclude=standin --no-xattrs -cf - . | docker run --rm -i --init --platform linux/amd64 --memory 4g \
        --network none --add-host updates.test:127.0.0.1 rust:1.92.0-bullseye \
        bash -c 'mkdir /w && tar -xof - -C /w && exec bash /w/rehearse_test.sh inside $0 </dev/null' "${2:-}"
    exit
fi

W=/w
mkdir -p "$W/1/scripts/test"
cp "$W/push_stub.sh" "$W/1/scripts/test/"
. "$W/1/scripts/test/push_stub.sh"
# The real programs know only the real paths
useradd -u 1000 -g users -M ableton
push 3.23
rm -rf /etc/init.d /data /var/run /run/push3 && ln -s "$R/etc/init.d" /etc/init.d && ln -s "$R/data" /data
ln -s "$R/var/run" /var/run
sed -i 's/\*\/push-manager | \*\/push-catalog) .*/__none__) ;;/' "$R/bin/scp" # they run here
H=/data/push-hack
ONE=1.0.0-beta.1-bench TWO=1.0.0-beta.2-bench THREE=1.0.0-beta.3-bench
U=http://127.0.0.1:7701/api/update

get() { curl -s -m 10 "$@"; }
field() { python3 -c 'import json,sys
d=json.load(sys.stdin)
for k in sys.argv[1].split("."): d=d.get(k) if isinstance(d,dict) else None
print("" if d is None else d)' "$1"; }
running() { get "http://127.0.0.1:7701/api/status" | field hack_version; }
until_is() { # <seconds> <what> <want> <command...>
    local end=$((SECONDS + $1)) what=$2 want=$3 have=
    shift 3
    while [ $SECONDS -lt $end ]; do
        have=$("$@" 2>/dev/null)
        [ "$have" != "$want" ] || return 0
        /bin/sleep 0.5
    done
    { get "$U/status"; tail -n 25 $H/logs/push-manager.log; } >>"$R/out"
    fail "$what: want '$want', got '$have'"
}
install() { REPO=$W/$1; run scripts/install.sh --yes ${2:-} || fail "install: exit $?"; }
users() { (cd /data && find push-hack/hacks/demo push-hack/data/demo .vst3 -type f -exec sha256sum {} + | sort -k 2); }
same_files() { users | diff - "$R/before" >>"$R/out" || fail "files of the user"; }

# --- the releases ---
number() { python3 -Ic 'import base64, sys; print(base64.b64decode(open(sys.argv[1]).read().split("\n")[1])[2:10][::-1].hex().upper())' "$1"; }
GOOD=$(number $W/keys/good.pub)
sign() { $W/minisign -S -s "$W/keys/$1.key" -m "$2/manifest.json" -x "$2/manifest.json.$GOOD.minisig"; }
SITE=$R/site
mkdir "$SITE"
offer() { # <folder> <version>
    rm -rf "${SITE:?}/files" && cp -r "$1" "$SITE/files"
    python3 - "$SITE" "$2" <<'P'
import json, os, sys
site, version = sys.argv[1:]
at = "https://updates.test:8443/files/"
files = [{"name": n, "browser_download_url": at + n, "size": os.path.getsize(f"{site}/files/{n}")} for n in sorted(os.listdir(site + "/files"))]
json.dump([{"tag_name": "v" + version, "name": version, "draft": False, "prerelease": True, "html_url": at, "assets": files}], open(site + "/releases", "w"))
P
}
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj /CN=test-ca -keyout "$R/ca.key" -out "$R/ca.pem" 2>/dev/null
openssl req -newkey rsa:2048 -nodes -subj /CN=updates.test -keyout "$R/tls.key" -out "$R/tls.csr" 2>/dev/null
printf 'subjectAltName=DNS:updates.test\nbasicConstraints=CA:FALSE\n' >"$R/tls.ext"
openssl x509 -req -in "$R/tls.csr" -CA "$R/ca.pem" -CAkey "$R/ca.key" -CAcreateserial -days 2 -extfile "$R/tls.ext" -out "$R/tls.pem" 2>/dev/null
cat "$R/ca.pem" >>/etc/ssl/certs/ca-certificates.crt
(cd "$SITE" && exec python3 -c 'import http.server, ssl, sys
s = http.server.ThreadingHTTPServer(("127.0.0.1", 8443), http.server.SimpleHTTPRequestHandler)
c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); c.load_cert_chain(sys.argv[1], sys.argv[2])
s.socket = c.wrap_socket(s.socket, server_side=True); s.serve_forever()' "$R/tls.pem" "$R/tls.key" >"$R/site.log" 2>&1) &
# Push Manager looks at most once a minute
look() {
    /etc/init.d/push-hack-push-manager stop >/dev/null
    /bin/sleep 1
    sed -i -E 's/"(last_try|last_check|next_check)": "[^"]*"/"\1": "0001-01-01T00:00:00Z"/' $H/update/release-state-bench.json 2>/dev/null
    /etc/init.d/push-hack-push-manager start >/dev/null
    until_is 20 "comes up" "$1" running
    get -X POST $U/check >"$R/status"
}
apply() { get -X POST -H 'Content-Type: application/json' -d "{\"version\":\"$1\"}" -w '%{http_code}' $U/apply; }
refused() { # <what> <version that runs>
    cat "$R/status" >>"$R/out"
    eq "release that it saw" "$(field latest.version <"$R/status")" "$3"
    [ "$(field available <"$R/status")" != True ] || fail "$1 is offered"
    [[ "$(apply "$3")" == *409 ]] || fail "$1 went in"
    eq "version that runs" "$(running)" "$2"
    echo "  refused ($1): $(field refused <"$R/status")"
}
state() { get $U/status | field apply.phase; }

# --- the rehearsal ---
if [ "${2:-}" != setup ]; then

CASE="the original"
mkdir -p $H/hacks/demo $H/data/demo /data/.vst3/Synth.vst3
echo '{"id":"demo","port":7711}' >$H/hacks/demo/hack.json
echo set >$H/data/demo/state
echo synth >/data/.vst3/Synth.vst3/x
users >"$R/before"
install original
until_is 20 "the original answers" 200 get -o /dev/null -w '%{http_code}' http://127.0.0.1:7701/
echo "ok: $CASE runs"

CASE="ours over it"
install 1 --bench
has "Found on your Push: Push Hack by Federico Pepe" || fail "text"
until_is 20 version $ONE running
until_is 20 "the Catalog" 200 get -o /dev/null -w '%{http_code}' http://127.0.0.1:7702/
same_files
echo "ok: $CASE"

CASE="a foreign name for the Push"
for P in 7701 7702; do
    eq "port $P, web site" "$(get -o /dev/null -w '%{http_code}' -A Mozilla/5.0 -H "Host: evil.example:$P" http://127.0.0.1:$P/)" 403
    eq "port $P, push.local" "$(get -o /dev/null -w '%{http_code}' -A Mozilla/5.0 -H "Host: push.local:$P" http://127.0.0.1:$P/)" 200
done
echo "ok: $CASE"

CASE="updates that must not go in"
rm -f $W/2/dist/*.minisig
offer $W/2/dist $TWO && look $ONE && refused "no signature" $ONE $TWO
cp -r $W/2/dist "$R/bad" && sign other "$R/bad"
offer "$R/bad" $TWO && look $ONE && refused "another key" $ONE $TWO
sign good "$R/bad" && sed -i 's/"built_at": "2/"built_at": "1/' "$R/bad/manifest.json"
offer "$R/bad" $TWO && look $ONE && refused "manifest changed after signing" $ONE $TWO
cp $W/2/dist/manifest.json "$R/bad/" && sign good "$R/bad"
printf x | dd of="$(ls "$R"/bad/*.tar.gz)" bs=1 seek=5000 conv=notrunc 2>/dev/null
offer "$R/bad" $TWO && look $ONE
[[ "$(apply $TWO)" == *202 ]] || fail "not started"
until_is 60 "archive changed" failed state
echo "  refused (archive changed): $(get $U/status | field apply.error)"
eq "version that runs" "$(running)" $ONE
echo "ok: $CASE"

CASE="update by button"
sign good $W/2/dist
offer $W/2/dist $TWO && look $ONE
eq offered "$(field available <"$R/status")" True
[[ "$(apply $TWO)" == *202 ]] || fail "not started"
until_is 90 version $TWO running
until_is 30 "record of the update" gone sh -c "[ -e $H/update/pending.json ] || echo gone"
eq "result" "$(field ok <$H/update/last_result.json)" True
eq "Catalog's version" "$($H/hacks/push-catalog/push-catalog -version)" $TWO
same_files
echo "ok: $CASE"

CASE="the older release again"
sign good $W/1/dist
offer $W/1/dist $ONE && look $TWO && refused "older" $TWO $ONE
echo "ok: $CASE"

CASE="a signed release that does not run"
B=$R/three
mkdir "$B" && tar -xzf $W/2/dist/*.tar.gz -C "$B"
python3 - "$B" $THREE <<'P'
import glob, hashlib, json, os, sys, tarfile
at, version = sys.argv[1:]
old = glob.glob(at + "/*")[0]
root = f"{at}/{os.path.basename(old).split('-1.0')[0]}-{version}"
os.rename(old, root)
for p in ("push-manager/push-manager", "push-catalog/push-catalog"):
    open(f"{root}/{p}", "w").write(f'#!/bin/sh\n[ "$1" != -version ] || {{ echo {version}; exit; }}\nexit 1\n')
sha = lambda f: hashlib.sha256(open(f, "rb").read()).hexdigest()
m = json.load(open(root + "/manifest.json"))
m["version"] = version
for f in m["files"]:
    f["sha256"], f["size"] = sha(f"{root}/{f['path']}"), os.path.getsize(f"{root}/{f['path']}")
json.dump(m, open(root + "/manifest.json", "w"))
name = os.path.basename(root) + ".tar.gz"
os.mkdir(at + "/dist")
with tarfile.open(f"{at}/dist/{name}", "w:gz") as t:
    t.add(root, os.path.basename(root))
m["tarball"] = {"name": name, "sha256": sha(f"{at}/dist/{name}"), "size": os.path.getsize(f"{at}/dist/{name}")}
json.dump(m, open(at + "/dist/manifest.json", "w"))
P
sign good "$B/dist"
offer "$B/dist" $THREE && look $TWO
[[ "$(apply $THREE)" == *202 ]] || fail "not started"
until_is 120 "result" False sh -c "python3 -c 'import json; print(json.load(open(\"$H/update/last_result.json\"))[\"ok\"])'"
until_is 60 "the version before is back" $TWO running
until_is 20 "the Catalog is back" 200 get -o /dev/null -w '%{http_code}' http://127.0.0.1:7702/
eq "Catalog's version" "$($H/hacks/push-catalog/push-catalog -version)" $TWO
echo "  $(field error <$H/update/last_result.json)"
same_files
echo "ok: $CASE: the one before came back"

CASE="back to the original, and to ours again"
install original
until_is 20 "the original answers" 200 get -o /dev/null -w '%{http_code}' http://127.0.0.1:7701/
[ "$(running)" != $TWO ] || fail "ours still runs"
install 2 --bench
until_is 20 version $TWO running
same_files
echo "ok: $CASE"

CASE="uninstall"
REPO=$W/2
run scripts/uninstall.sh --yes || fail "exit $?"
cmp "$PUSH3" "$R/orig" || fail "push3 is not Ableton's"
ls /etc/init.d | grep '^push-hack-' && fail "a service is left"
for P in 7701 7702; do get -o /dev/null http://127.0.0.1:$P/ && fail "port $P still answers"; done
[ -e /data/.vst3/Synth.vst3/x ] || fail "plugin of the user is gone"
echo "ok: $CASE"

fi

# --- the installer app's way: push-manager -setup, no scripts ---

ls $W/2/dist/*.minisig >/dev/null 2>&1 || sign good $W/2/dist

# Processes that Push Manager takes for Live and the Push app. The path of the hook is a wrong one: only its
# name counts, and it must not be loaded into sleep
rm "$R/bin/ps" "$R/bin/start-stop-daemon"
# In the place of the real one: Push Manager starts Live with the variables of a boot, so without ours
rm -f /sbin/start-stop-daemon
{ printf '#!/bin/bash\nR=%s LOG=%s\n' "$R" "$LOG"; cat; } >/sbin/start-stop-daemon <<'E'
echo "start:${LD_PRELOAD:-none}" >>"$LOG"
export H=${LD_PRELOAD:+/none$LD_PRELOAD}
unset LD_PRELOAD
(exec -a /opt/push3/XPython3Exe bash "$R/push3-launcher.py" </dev/null >/dev/null 2>&1) &
echo $! >"$R/var/lib/push3.pid"
E
chmod 755 /sbin/start-stop-daemon
cat >"$R/push3-launcher.py" <<'E'
(exec -a /opt/push3/Live /bin/sleep 9999) &
(export LD_PRELOAD=$H; exec -a /opt/push3/Push3 /bin/sleep 9999) &
wait
E
new_push() {
    pkill -9 -f '^/opt/push3/' || true
    push 3.23
    "$PUSH3" stop; "$PUSH3" start
    cp "$R/etc/os-release" /etc/os-release
    mkdir -p "/data/Music/Ableton/User Library"
    : >"$LOG"
}
D=/data/push-hack-setup
send() {
    rm -rf $D && mkdir -m 700 $D && cp $W/2/dist/*.tar.gz $W/2/dist/manifest.json $W/2/dist/*.minisig $D
    tar -xzOf $D/*.tar.gz --wildcards '*/push-manager/push-manager' >$D/setup && chmod 755 $D/setup
}
setup() { $D/setup -setup "$@"; }
now() { setup state | field "$1"; }
work() { # <seconds> <ok> <verb> [options]
    local most=$1 ok=$2
    shift 2
    setup "$@" >>"$R/out" || fail "$1 did not start"
    until_is "$most" "$1 ends" True now done
    { setup state; cat $D/setup.log; } >>"$R/out"
    eq "$1 went well" "$(now ok)" "$ok"
}
hooked() { grep -qz push_hook.so "/proc/$(pgrep -f '^/opt/push3/Push3')/environ" && echo yes || echo no; }

CASE="setup: a Push without anything"
new_push
send
eq "found" "$(setup look | field found)" none
work 90 True install
eq "notes" "$(now notes)" "[]"
until_is 5 version $TWO running
eq "screen in the Push app" "$(hooked)" yes
[ -e "/data/Music/Ableton/User Library/Remote Scripts/PushHack/__init__.py" ] || fail "Remote Script"
eq "found" "$(setup look | field found)" ours
echo "ok: $CASE"

CASE="setup: repair after an AbletonOS update"
rm -f /etc/init.d/push-hack-* "$R"/etc/rc5.d/*
cp "$R/orig" "$PUSH3" && chmod 755 "$PUSH3"
pkill -f '^/data/push-hack/hacks/push-'; "$PUSH3" stop; "$PUSH3" start
eq "it says so" "$(setup look | field start)" False
eq "screen in the Push app" "$(hooked)" no
work 90 True repair
until_is 5 version $TWO running
eq "screen in the Push app" "$(hooked)" yes
echo "ok: $CASE"

CASE="setup: cut in the middle, then again"
setup install >/dev/null
until_is 60 "step" services now step
setup install >/dev/null && fail "two at once"
pkill -9 -f -- '-setup work'
until_is 5 "end" True now done
eq "ok" "$(now ok)" False
work 90 True install
until_is 5 version $TWO running
[ ! -e $D/before ] || fail "copies are left"
echo "ok: $CASE"

CASE="setup: uninstall"
work 90 True uninstall -purge
cmp "$PUSH3" "$R/orig" || fail "push3 is not Ableton's"
eq "screen in the Push app" "$(hooked)" no
[ -z "$(ls /etc/init.d | grep push-hack; ls "$R/etc/rc5.d" | grep push-hack; ls -d /data/push-hack 2>/dev/null)" ] || fail "something is left"
setup clean >/dev/null
[ ! -e $D ] || fail "its own folder is left"
echo "ok: $CASE"

CASE="setup: over the original, and ours does not come up"
new_push
mkdir -p $H/hacks/demo && echo demo >$H/hacks/demo/hack.json
install original
until_is 20 "the original answers" 200 get -o /dev/null -w '%{http_code}' http://127.0.0.1:7701/
send
eq "found" "$(setup look | field found)" original
# framebuf and midiflt: how Push Manager and the hook talk, both write them while they run
sums() { find $H/hacks /etc/init.d/ /data/Music -type f ! -name '*.log' ! -name framebuf ! -name midiflt -exec sha256sum {} + | sort -k 2; }
sums >"$R/before"
# Takes the port when the original lets it go
python3 -c 'import socket, time
s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
while 1:
    try: s.bind(("0.0.0.0", 7701)); break
    except OSError: time.sleep(0.01)
s.listen(); time.sleep(999)' &
THIEF=$!
work 120 False install
echo "  $(now error)"
kill $THIEF; wait $THIEF 2>/dev/null
sums | diff "$R/before" - >>"$R/out" || fail "not as before"
/etc/init.d/push-hack-push-manager stop >/dev/null; /etc/init.d/push-hack-push-manager start >/dev/null
until_is 20 "the original answers" 200 get -o /dev/null -w '%{http_code}' http://127.0.0.1:7701/
work 90 True install
until_is 5 version $TWO running
eq "hack of the user" "$(cat $H/hacks/demo/hack.json)" demo
echo "ok: $CASE"

pkill -9 -f '^/opt/push3/'
end_app
echo "rehearse_test: ok"
