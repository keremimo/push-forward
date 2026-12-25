#!/bin/bash
# Test package-release.sh on a copy of the repo, with stand-in binaries. Needs
# make and python3. Run: make test-scripts
set -euo pipefail
REPO=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
R=$(mktemp -d)
trap 'rm -rf "$R"' EXIT
unset PUSH_HACK_VERSION

fail() { echo "FAIL: $*"; exit 1; }

copy() { mkdir -p "$R/$(dirname "$1")"; cp -R "$REPO/$1" "$R/$1"; }
for F in VERSION brand.env releasemeta.json remote-script lib scripts/package-release.sh \
    crates/push-shm/src/lib.rs hacks/push-display/{push_hook.so,start-guard,guard-watch,known-os}; do
    copy "$F"
done
for P in push-manager push-catalog; do
    mkdir -p "$R/hacks/$P"
    printf 'all:\n\tmkdir -p build && echo %s >build/%s\n' "$P" "$P" >"$R/hacks/$P/Makefile"
done

bash "$R/scripts/package-release.sh" >"$R/out" 2>&1 || { cat "$R/out"; fail "package-release.sh"; }

mkdir "$R/x"
tar -xzf "$R"/dist/*.tar.gz -C "$R/x"
python3 - "$R" "$REPO" <<'PY'
import glob, hashlib, json, os, sys
r, repo = sys.argv[1], sys.argv[2]
def fail(msg): sys.exit("FAIL: " + msg)
top = glob.glob(r + "/x/*")[0]
inside = json.load(open(top + "/manifest.json"))
loose = json.load(open(r + "/dist/manifest.json"))
if inside["files"] != loose["files"]: fail("two manifests list other files")
want = json.load(open(repo + "/releasemeta.json"))["layout"]
for m in (inside, loose):
    if type(m.get("layout")) is not int or m["layout"] != want or want < 1: fail("layout is %r" % m.get("layout"))
    if "needs_reinstall" in m: fail("needs_reinstall is still there")
files = {f["path"]: f for f in inside["files"]}
for name, mode in (("known-os", 0o644), ("guard-watch", 0o755), ("start-guard", 0o755)):
    path = "push-display/" + name
    if path not in files: fail(path + " not in the manifest")
    data = open(repo + "/hacks/push-display/" + name, "rb").read()
    f = files[path]
    if sorted(f) != ["path", "sha256", "size"]: fail(path + ": other fields")
    if f["sha256"] != hashlib.sha256(data).hexdigest(): fail(path + ": SHA-256")
    if f["size"] != len(data): fail(path + ": size")
    got = os.path.join(top, path)
    if not os.path.isfile(got) or open(got, "rb").read() != data: fail(path + ": not in the tarball")
    if os.stat(got).st_mode & 0o777 != mode: fail(path + ": mode %o" % (os.stat(got).st_mode & 0o777))
# every file in the tarball has an entry, the updater refuses others
have = {os.path.relpath(os.path.join(d, n), top) for d, _, ns in os.walk(top) for n in ns}
if have != set(files) | {"manifest.json"}: fail("tarball and manifest differ: %s" % (have ^ set(files)))
PY

# --- the number: same files = same number, whenever it is built ---
number() { bash "$R/scripts/package-release.sh" 2>&1 | tail -n 1; }
FIRST=$(tail -n 1 "$R/out")
WANT=$(python3 - "$R" <<'PY'
import hashlib, json, sys
files = json.load(open(sys.argv[1] + "/dist/manifest.json"))["files"]
lines = sorted("%s  %s\n" % (f["sha256"], f["path"]) for f in files)
print(hashlib.sha256("".join(lines).encode()).hexdigest())
PY
)
[ "$FIRST" = "$WANT" ] || fail "number is '$FIRST', want '$WANT'"
sleep 1 # another built_at
[ "$(number)" = "$FIRST" ] || fail "second build has another number"
echo >>"$R/hacks/push-display/known-os"
[ "$(number)" != "$FIRST" ] || fail "other file, same number"

# --- no layout number, no release ---
cp "$R/releasemeta.json" "$R/meta"
for META in '{}' '{"needs_reinstall": false}' '{"layout": 0}' '{"layout": -1}' '{"layout": "1"}' '{"layout": 1.5}' '{"layout": true}' \
    '{"layout": 1}' '{\n  "layout": 1, "layout": 2\n}' '{\n  "layout": 1,\n  "layout": 2\n}'; do # good JSON, but install.sh reads it by lines
    printf "$META\n" >"$R/releasemeta.json"
    rm -rf "$R/dist"
    bash "$R/scripts/package-release.sh" >"$R/out" 2>&1 && fail "$META: exit 0"
    grep -q "layout" "$R/out" || fail "$META: does not say why"
    [ -z "$(ls "$R"/dist/*.tar.gz 2>/dev/null)" ] || fail "$META: made a release"
done
cp "$R/meta" "$R/releasemeta.json"
number >/dev/null

# --- the archive does not say who made it ---
tar -tvzf "$R"/dist/*.tar.gz | grep -F "$(id -un)" && fail "user name in the archive"
gzip -dc "$R"/dist/*.tar.gz | LC_ALL=C grep -aqE 'xattr|com\.apple' && fail "Mac attributes in the archive"
echo "package_test: ok"
