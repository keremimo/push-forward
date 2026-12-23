"""Reads recordings (README.md says what the lines mean).

  compare.py diff OLD NEW          names each case that differs. Exit 1 if one does
  compare.py coverage COPY OUT     what no case reaches, against unreached.txt; writes
                                   OUT/coverage.txt. COPY: the sources from overlay.py
  compare.py png RGBA PNG          a picture for people
  compare.py pixel RGBA RGBA       the first pixel that differs. Exit 1 if one does
  compare.py case REC CASE         the lines of one case"""
import json
import os
import re
import struct
import sys
import zlib
from collections import Counter, defaultdict

HERE = os.path.dirname(os.path.abspath(__file__))
MODULE = "github.com/federico-pepe/ableton-push-hack/core/"
SHOWN = 20


def files(folder):
    return sorted(f for f in os.listdir(folder) if f.endswith(".txt") and f != "coverage.txt")


def cases(path):
    """{case: its lines}, in order. Icons and themes belong to the file."""
    out, name = {"": []}, ""
    with open(path, encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\n")
            kind = line[2:line.index('"', 2)]
            if kind == "case":
                name = json.loads(line)[1]
                out[name] = []
            else:
                out["" if kind in ("icon", "theme") else name].append(line)
    out[""].sort()
    return out


def cut(line):
    return line if len(line) < 300 else line[:300] + "... (%d characters)" % len(line)


def diff(old, new):
    bad = 0
    for f in sorted(set(files(old)) | set(files(new))):
        have = [os.path.exists(os.path.join(d, f)) for d in (old, new)]
        if have != [True, True]:
            print("%s: only %s" % (f, "before" if have[0] else "now"))
            bad += 1
            continue
        a, b = cases(os.path.join(old, f)), cases(os.path.join(new, f))
        for name in list(a) + [n for n in b if n not in a]:
            was, now = a.get(name), b.get(name)
            if was == now:
                continue
            bad += 1
            print("%s: %s" % (f, name or "(icons and themes)"))
            if bad > SHOWN:
                continue
            if was is None or now is None:
                print("  the case is %s" % ("new" if was is None else "gone"))
                continue
            i = next((i for i, (x, y) in enumerate(zip(was, now)) if x != y), min(len(was), len(now)))
            print("  line %d of the case\n  before: %s\n  now:    %s" % (
                i + 1, cut(was[i]) if i < len(was) else "(nothing)", cut(now[i]) if i < len(now) else "(nothing)"))
        if a == b and list(a) != list(b):
            print("%s: the cases have another order" % f)
            bad += 1
    if bad:
        print("%d cases differ%s" % (bad, ", lines shown for the first %d" % SHOWN if bad > SHOWN else ""))
    return bad != 0


# ---- coverage

# In Push Manager: functions that draw, send, or change a shared file, and those that call one of them.
# What calls those is not looked at: it decides when, and does nothing itself
OURS = re.compile(r"image\.NRGBA|widgets\.|gfx\.|gtext\.|sendSeq|midiOut\b|alsaseq\.|recStore\(|recMmap\(|shm\.|reserve\(|SetNRGBA|BotLEDColors")


def functions(path):
    """(name, first line, last line, text) of each function."""
    with open(path) as f:
        lines = f.read().split("\n")
    i = 0
    while i < len(lines):
        m = re.match(r"(?:func (?:\([^)]*?(\w+)\) )?(\w+)|var (\w+) = func)\b", lines[i])
        if m:
            end = i
            if not lines[i].endswith("}") or lines[i].endswith("{"):
                while end < len(lines) - 1 and not re.match(r"\}", lines[end]):
                    end += 1
            name = (m[1] + "." if m[1] else "") + (m[2] or m[3])
            yield name, i + 1, end + 1, "\n".join(lines[i:end + 1])
            i = end
        i += 1


def ours(copy, paths):
    """(file, function) of all that count in Push Manager."""
    all_of = {(p, name): text for p in paths for name, _, _, text in functions(os.path.join(copy, p))}
    do = {k for k, text in all_of.items() if OURS.search(text)}
    call = re.compile(r"\b(?:%s)\(" % "|".join(sorted({name.split(".")[-1] for _, name in do})))
    return do | {k for k, text in all_of.items() if call.search(re.sub(r"^func (?:\([^)]*\) )?\w+", "", text))}


def coverage(copy, out):
    hit = defaultdict(int)
    for f in ("core.cover", "manager.cover"):
        with open(os.path.join(out, f)) as g:
            for line in g:
                m = re.match(r"(\S+):(\d+)\.(\d+),(\d+)\.(\d+) \d+ (\d+)", line)
                if m:
                    path = m[1].replace(MODULE, "core/").replace("push-manager/", "hacks/push-manager/src/")
                    hit[path, int(m[2]), int(m[4]), int(m[3]), int(m[5])] += int(m[6])
    allowed, used = [], set()
    with open(os.path.join(HERE, "unreached.txt")) as f:
        for line in f:
            if line.strip() and not line.startswith("#"):
                path, name, text, why = [p.strip() for p in line.split(" | ")]
                allowed.append((path, name, text, why))
    unreached, total, reached = [], 0, 0
    missed = []
    paths = sorted({k[0] for k in hit if not os.path.basename(k[0]).startswith("zrec")})
    counts = ours(copy, [p for p in paths if p.startswith("hacks/")])
    for path in paths:
        with open(os.path.join(copy, path)) as f:
            lines = f.read().split("\n")
        blocks = [(a, b, n, at) for (p, a, b, at, _), n in hit.items() if p == path]
        for name, first, last, text in functions(os.path.join(copy, path)):
            if path.startswith("hacks/") and (path, name) not in counts:
                continue
            inside = [b for b in blocks if first <= b[0] and b[1] <= last]
            total += len(inside)
            for a, b, n, _ in sorted(inside):
                if n:
                    reached += 1
                    continue
                # A block starts behind "{": the line that says more is that one, or the next
                said = lines[a - 1].strip()
                why = next((x for x in allowed if x[0] == path and x[1] in ("*", name) and (x[2] == "*" or x[2] in said)), None)
                if why:
                    used.add(why)
                else:
                    missed.append("%s:%d %s: %s" % (path, a, name, said))
    for m in missed:
        print("no case reaches " + m)
    for a in allowed:
        if a not in used:
            print("unreached.txt: reached now, or gone: " + " | ".join(a[:3]))

    # Which cases call which function
    with open(os.path.join(copy, "functions.json")) as f:
        listed = json.load(f)
    own, screens, groups = Counter(), defaultdict(Counter), {}
    for f in files(out):
        for name, lines in cases(os.path.join(out, f)).items():
            if name:
                groups.setdefault(f, Counter())[name.split("/")[0]] += 1
            for kind in {line[2:line.index('"', 2)] for line in lines}:
                if f == "screens.txt":
                    screens[kind][name.split("/")[0]] += 1
                else:
                    own[kind] += 1
    text = ["Made by record.sh: which case covers what", "", "Functions of core/gfx and core/push3 (cases of their own; screens that call them)"]
    silent = []
    for package, kinds in listed.items():
        for kind, names in kinds.items():
            for n in names.split():
                if kind == "stays":
                    text.append("  %s.%s: stays in Go, no case" % (package.split("/")[-1], n))
                    continue
                if not own[n]:
                    silent.append(n)
                text.append("  %s.%s: %d; %s" % (package.split("/")[-1], n, own[n], ", ".join("%s %d" % x for x in sorted(screens[n].items())) or "no screen"))
    for f, g in groups.items():
        if f != "draw.txt":
            text += ["", "%s: %d cases" % (f, sum(g.values()))] + ["  %s: %d" % x for x in g.items()]
    text += ["", "Go blocks that draw, send or store: %d, reached %d. Not reached (unreached.txt):" % (total, reached)]
    text += ["  %s %s: %s" % (p, n, why) for p, n, _, why in allowed]
    with open(os.path.join(out, "coverage.txt"), "w") as f:
        f.write("\n".join(text) + "\n")
    for n in silent:
        print("no case calls " + n)
    return bool(missed or silent or len(used) != len(allowed))


# ---- pictures: "W H", new line, 4 bytes for each pixel

def picture(path):
    with open(path, "rb") as f:
        w, h = map(int, f.readline().split())
        return w, h, f.read()


def png(path, to):
    w, h, px = picture(path)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\0" + px[y * w * 4:(y + 1) * w * 4] for y in range(h))
    with open(to, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def pixel(a, b):
    (w, h, x), (w2, h2, y) = picture(a), picture(b)
    if (w, h) != (w2, h2):
        print("sizes differ: %d x %d and %d x %d" % (w, h, w2, h2))
        return True
    bad = [i for i in range(w * h) if x[i * 4:i * 4 + 4] != y[i * 4:i * 4 + 4]]
    if not bad:
        print("same picture")
        return False
    i = bad[0]
    print("first pixel that differs: x %d, y %d: #%s and #%s. %d in all" % (i % w, i // w, x[i * 4:i * 4 + 4].hex(), y[i * 4:i * 4 + 4].hex(), len(bad)))
    return True


def one_case(folder, name):
    for f in files(folder):
        lines = cases(os.path.join(folder, f)).get(name)
        if name and lines is not None:
            print("%s: %s" % (f, name))
            print("\n".join("  " + cut(x) for x in lines))
            return False
    print("no case with this name: " + name)
    return True


if __name__ == "__main__":
    run = {"diff": diff, "coverage": coverage, "png": png, "pixel": pixel, "case": one_case}
    if len(sys.argv) != 4 or sys.argv[1] not in run:
        sys.exit(__doc__)
    sys.exit(1 if run[sys.argv[1]](*sys.argv[2:]) else 0)
