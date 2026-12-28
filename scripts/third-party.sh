#!/bin/sh
# third-party.sh: names and licence texts of all that others wrote and that is in our programs, into
# THIRD-PARTY.txt. Push Manager shows it on its page About. Run it after a change of Cargo.lock,
# rust-toolchain.toml, .go-version or noVNC.
# third-party.sh check: is the file still right? 1 if not.
# Needs cargo with the toolchain of rust-toolchain.toml, Go and python3. Stops if something has no licence text.
set -eu
cd "$(dirname "$0")/.."
GOTOOLCHAIN=go$(cat .go-version)
export GOTOOLCHAIN
OUT=$(mktemp)
trap 'rm -f "$OUT"' EXIT
GO_LICENSE="$(go env GOROOT)/LICENSE" RUST_DOC="$(rustc --print sysroot)/share/doc/rust" python3 - >"$OUT" <<'PY'
import html, json, os, re, subprocess, sys

PROGRAMS = ["push-manager", "plugin-window", "plugin-link", "push-catalog", "push-hook"]
# Of Rust's own library, what a Linux program gets
STD = ["cfg-if", "gimli", "hashbrown", "libc", "rustc-demangle"]
# No text in the package, but in one of the same authors and the same repo
SAME = {"com-scrape-types": "vst3"}
# No file with the text in the package: it is at the top of its src/lib.rs, and a copy of it here
OWN = {"qrcodegen": "scripts/licenses/qrcodegen.txt"}

all_ = []  # name, licence, text


def read(path):
    with open(path, encoding="utf-8") as f:
        return f.read()


def add(name, licence, *texts):
    texts = ["\n".join(line.rstrip() for line in t.strip("\n").splitlines()) for t in texts]
    if not any(texts):
        sys.exit(f"third-party.sh: no licence text for {name} ({licence})")
    all_.append((name, licence, "\n\n".join(texts)))


def files(folder):
    """The MIT text if there is a choice, and all that is no choice."""
    word = re.compile(r"(licen[cs]e|copying|copyright|notice|unlicense)", re.I)
    names = []
    for n in sorted(n for n in os.listdir(folder) if word.match(n)):
        inner = os.path.join(folder, n)
        # a folder LICENSES with one file for each licence
        names += [os.path.join(n, m) for m in sorted(os.listdir(inner))] if os.path.isdir(inner) else [n]
    base = os.path.basename
    if any("MIT" in base(n).upper() for n in names):
        other = re.compile(r"apache|isc|zlib|0bsd|unlicense|boost|copying", re.I)
        names = [n for n in names if not other.search(base(n))]
    elif any("apache" in base(n).lower() for n in names):
        names = [n for n in names if "boost" not in base(n).lower()]
    return [read(os.path.join(folder, n)) for n in names]


meta = json.loads(subprocess.run(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", "x86_64-unknown-linux-musl"],
    stdout=subprocess.PIPE, check=True).stdout)
packages = {p["id"]: p for p in meta["packages"]}
needs = {n["id"]: n["deps"] for n in meta["resolve"]["nodes"]}
todo = [i for i in meta["workspace_members"] if packages[i]["name"] in PROGRAMS]
if len(todo) != len(PROGRAMS):
    sys.exit("third-party.sh: a program has another name now")
seen = set()
while todo:
    one = todo.pop()
    if one in seen:
        continue
    seen.add(one)
    for d in needs[one]:
        macro = any("proc-macro" in t["kind"] for t in packages[d["pkg"]]["targets"])  # only while it builds
        if not macro and any(k["kind"] is None for k in d["dep_kinds"]):
            todo.append(d["pkg"])
others = {packages[i]["name"]: packages[i] for i in seen}
for one in seen:
    p = packages[one]
    if p["source"]:
        texts = files(os.path.dirname(p["manifest_path"]))
        if not texts and p["name"] in SAME:
            texts = files(os.path.dirname(others[SAME[p["name"]]]["manifest_path"]))
        if not texts and p["name"] in OWN:
            texts = [read(OWN[p["name"]])]
        add(f"{p['name']} {p['version']}", p["license"], *texts)

doc = os.environ["RUST_DOC"]
add("Rust, its standard library", "MIT OR Apache-2.0",
    "Copyright (c) The Rust Project Contributors", read(doc + "/licenses/MIT.txt"))
library = read(doc + "/COPYRIGHT-library.html").split("<h3>")[1:]
for name in STD:
    part = next((x for x in library if re.match(r"\W*" + name + r"-\d", x)), None)
    if not part:
        sys.exit(f"third-party.sh: {name} is not in Rust's library any more")
    title = re.match(r"\W*([^<]+)", part).group(1).replace(name + "-", name + " ")
    texts = re.findall(r"<code>([^<]*)</code></summary>\s*<pre>(.*?)</pre>", part, re.S)
    mit = [html.unescape(t) for n, t in texts if "MIT" in n.upper()]
    add(f"{title} (in Rust's library)", "MIT OR Apache-2.0", *mit)
add("musl", "MIT", read("scripts/licenses/musl.txt"))
add("Go, its standard library, and basicfont of golang.org/x/image", "BSD-3-Clause", read(os.environ["GO_LICENSE"]))
add("WebView2 SDK, the names of its interfaces, in web-view.dll", "BSD-3-Clause", read("scripts/licenses/webview2.txt"))
add("mingw-w64 runtime, in web-view.dll", "ZPL-2.1", read("scripts/licenses/mingw-w64.txt"))
add("Tamzen, a font", "its own", read("scripts/licenses/tamzen.txt"))
novnc = "hacks/push-manager/src/ui/novnc/"
add("noVNC 1.6.0", "MPL-2.0. Its source, not changed: /novnc/core/ on this Push, and https://github.com/novnc/noVNC",
    read(novnc + "LICENSE.txt"))
add("pako, in noVNC", "MIT AND Zlib", read(novnc + "vendor/pako/LICENSE"))

groups = {}
for name, licence, text in sorted(all_, key=lambda x: (x[0].lower(), x[0])):
    groups.setdefault(text, []).append(f"{name} ({licence})")
print("Software of others in our programs. Made by scripts/third-party.sh, do not change it by hand.")
print("Where a licence can be chosen, the text here is the chosen one.")
for text, names in groups.items():
    print("\n" + "=" * 78)
    print("\n".join(names))
    print("-" * 78 + "\n")
    print(text)
PY
if [ "${1:-}" = check ]; then
    cmp -s "$OUT" THIRD-PARTY.txt || { echo "THIRD-PARTY.txt is old. Run scripts/third-party.sh" >&2; exit 1; }
    echo "THIRD-PARTY.txt is right."
else
    cat "$OUT" >THIRD-PARTY.txt
    echo "THIRD-PARTY.txt: $(grep -c '^=====' THIRD-PARTY.txt) texts"
fi
