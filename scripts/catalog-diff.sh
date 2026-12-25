#!/bin/sh
# catalog-diff.sh FILE: compare our list of hacks, catalog/catalog.json, with another one, such as the
# original's that you downloaded. Only prints: what is in the list is installed as root, so a person decides.
# 0: the same, 1: not the same, 2: a file cannot be read. Needs python3.
[ $# = 1 ] || { sed -n '2,4s/^# *//p' "$0" >&2; exit 2; }
exec python3 - "$(dirname "$0")/../catalog/catalog.json" "$1" <<'PY'
import json, sys


def read(path):
    try:
        with open(path, encoding="utf-8") as f:
            all_ = json.load(f)
        return all_, {hack["id"]: hack for hack in all_["hacks"]}
    except (OSError, ValueError, KeyError, TypeError) as e:
        print(f"{path}: not a list of hacks: {e!r}", file=sys.stderr)
        sys.exit(2)


def show(value):
    # ascii: somebody else wrote it, and it goes to a terminal
    return "(nothing)" if value is None else json.dumps(value)


(our, ours), (their, theirs) = read(sys.argv[1]), read(sys.argv[2])
lines = []
for key in sorted((our.keys() | their.keys()) - {"hacks"}):
    if our.get(key) != their.get(key):
        lines.append(f"{key}: ours {show(our.get(key))}, theirs {show(their.get(key))}")
for id_ in sorted(ours.keys() | theirs.keys()):
    if id_ not in ours:
        lines.append(f"new in theirs: {show(id_)}")
        lines += [f"    {show(key)}: {show(value)}" for key, value in theirs[id_].items() if key != "id"]
    elif id_ not in theirs:
        lines.append(f"only in ours: {show(id_)}")
    else:
        a, b = ours[id_], theirs[id_]
        for key in sorted(a.keys() | b.keys()):
            if a.get(key) != b.get(key):
                lines.append(f"{show(id_)}, {show(key)}: ours {show(a.get(key))}, theirs {show(b.get(key))}")
print("\n".join(lines) or "The same.")
sys.exit(1 if lines else 0)
PY
