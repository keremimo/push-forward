#!/bin/bash
# Is the name only in brand.env? Builds a copy of the repo with another name, then looks for
# the old one in ours. Needs Go, make and python3. Run: bash scripts/test/name_test.sh
# push-manager is a stand-in: only what its Makefile stamps into it. FULL=1 builds the real one too (Docker,
# 7 minutes) and looks into that.
set -uo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
C=$(mktemp -d)
trap 'rm -rf "$C" "${R:-$C}"' EXIT
BAD=0
bad() { echo "FAIL: $*"; BAD=1; }
# In two parts, so that this file does not have it
NEW=Zyx; NEW=${NEW}wv
LOW=zyx; LOW=${LOW}wv
URL='http://catalog.invalid/list?a=1&b=2' # & is special in sed

# --- a copy with another name ---

(cd "$ROOT" && git ls-files -coz --exclude-standard | COPYFILE_DISABLE=1 tar --null -T - -cf -) | tar -xf - -C "$C" || exit 1
sed -e "s|^NAME=.*|NAME=\"$NEW\"|" -e "s|^SLUG=.*|SLUG=\"$LOW\"|" -e "s|^CATALOG_URL=.*|CATALOG_URL=\"${URL/&/\\&}\"|" \
    "$ROOT/brand.env" >"$C/brand.env"
if [ -z "${FULL:-}" ]; then
    cp "$ROOT/scripts/test/rust_standin.sh" "$C/scripts/rust-program.sh"
    printf '#!/bin/sh\n' >"$C/scripts/program-sources.sh"
fi
for P in push-manager push-catalog; do
    make -C "$C/hacks/$P" >"$C.log" 2>&1 || { cat "$C.log"; bad "make $P"; }
    grep -qF "$NEW" "$C/hacks/$P/$P" || bad "name not in the program $P"
done
rm -f "$C.log"
if [ -n "${FULL:-}" ]; then
    LC_ALL=C grep -aqF "$NEW's screen is off" "$C/hacks/push-manager/push-manager" || bad "new name not in the texts of push-manager"
    # May stay: the credit, and comments in the web page
    LEFT=$(LC_ALL=C grep -aoE '.{0,40}Push Hack.{0,30}' "$C/hacks/push-manager/push-manager" | grep -vF 'Push Hack by Federico Pepe' | grep -vE '//|/\*|<!--')
    [ -z "$LEFT" ] || bad "old name in push-manager: $LEFT"
fi
# Builds write it into programs only
FOUND=$(cd "$C" && grep -rIl "$NEW" . | grep -vE '^\./(brand\.env$|plans/|hacks/push-(manager|catalog)/(build/)?push-(manager|catalog)$)')
[ -z "$FOUND" ] || bad "name written into: $FOUND"
make -C "$C" brand >/dev/null || bad "make brand"
for F in README.md MANUAL.md; do
    grep -q "^# .*$NEW" "$C/$F" || bad "make brand: name not in $F"
    grep -F '<!-- brand -->Push Hack' "$C/$F" && bad "make brand: old name in $F"
    grep -F '<!-- brand -->' "$ROOT/$F" | grep -vqF "$(. "$ROOT/brand.env" && echo "$NAME")" && bad "$F has another name than brand.env: run make brand"
done

# The scripts, with a made-up Push. Sets HOME, so after the builds.
. "$C/scripts/test/push_stub.sh"
push 3.23
run scripts/install.sh --yes --dry-run || bad "dry run: exit $?"
has "$NEW" || bad "name not in the dry run"
has "[$LOW]" || bad "short name not in the dry run"
has "Push Hack" && bad "old name in the dry run: $(grep -F 'Push Hack' "$R/out")"
run scripts/install.sh --yes --hack push-catalog || { tail "$R/out"; bad "install: exit $?"; }
grep -qF "\"registry\": \"$URL\"" "$R/data/push-hack/hacks/push-catalog/hack.json" || bad "hack.json has not the catalog address of brand.env: $(grep '"registry"' "$R/data/push-hack/hacks/push-catalog/hack.json")"
end_app

# --- the old name in ours ---

cd "$ROOT" && git ls-files -coz --exclude-standard | python3 -c '
import fnmatch, re, sys
allowed = []
for line in open("scripts/test/old-name-allowed.txt"):
    if line.strip() and not line.startswith("#"):
        file, text, reason = (x.strip() for x in line.split(" | "))
        assert reason
        allowed.append((file, text))
SLASH = r"/\*.*?\*/|(?:^|(?<=\s))//[^\n]*"
HASH = r"(?:^|(?<=\s))#[^\n]*"
kinds = {"go": SLASH, "js": SLASH, "c": SLASH, "h": SLASH, "cpp": SLASH, "rs": SLASH, "css": SLASH,
         "html": r"<!--.*?-->|" + SLASH, "md": None, "json": None, "txt": None, "xml": None}
bad = 0
for file in sys.stdin.read().split("\0"):
    if not file or file == "CHANGELOG.md" or file.startswith("plans/") or file.startswith(("scripts/test/old-name", "scripts/test/name_test")):
        continue
    try:
        text = open(file, encoding="utf-8").read()
    except (UnicodeDecodeError, FileNotFoundError, IsADirectoryError):
        continue # programs, pictures
    lines = text.split("\n")
    comment = kinds.get(file.rsplit(".", 1)[-1], HASH)
    if comment: # keep the line numbers
        text = re.sub(comment, lambda m: "\n" * m.group().count("\n"), text, flags=re.S | re.M)
    for n, line in enumerate(text.split("\n")):
        if not re.search("push hack", line, re.I):
            continue
        if any(fnmatch.fnmatch(file, f) and (t == "*" or t in lines[n]) for f, t in allowed):
            continue
        print(f"old name: {file}:{n + 1}: {line.strip()[:120]}")
        bad += 1
if bad:
    sys.exit(f"{bad} lines with the old name")
' || bad "old name, see above"

[ $BAD = 0 ] || exit 1
echo "name_test: ok"
