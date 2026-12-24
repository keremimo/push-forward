#!/usr/bin/env python3
"""Plugin install helper. Stdlib only, Python 3.10. Input is untrusted.

    unpack <archive> <dir> [--only GLOB]... [--max-bytes N] [--max-files N]
    scan <dir>
    convert <dir> <out> [--glob G] [--known digests.txt] [--max-bytes N] [--max-files N]
    digests <dir>
    originals <dir> <out> [--beside DIR]...
    try <bundle> <class_id> <dir>

One JSON line on stdout. Error: {"error": ...}, exit 1.
Sits beside formats.py, unpack.py and plugin_info.py (repo: ../../pluginracks).
"""
import argparse
import ctypes
import json
import os
import selectors
import signal
import stat
import struct
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import formats
from unpack import CHUNK, HEADER_MAX, MAX_BYTES, MAX_FILES, Calm, JobError, matcher, unpack

PRESET_MAX = 64 << 20     # bigger is no preset (banks aside)
STALL = 10.0
MAX_DEATHS = 20
EXT = formats.EXT


# ---- names and files ----

def files_under(top):
    """(relative path, full path) of regular files, sorted. No links, no FIFOs."""
    found = []
    for folder, _, names in os.walk(top):
        for name in names:
            path = os.path.join(folder, name)
            if stat.S_ISREG(os.lstat(path).st_mode):
                found.append((os.path.relpath(path, top), path))
    return sorted(found)


def need_folder(path):
    if not os.path.isdir(path):
        raise JobError("There is no folder %s." % path)


# ---- scan, convert, digests ----

def presets_in(path, rel):
    """Yield (name, Preset or ValueError) for one file. name is rel for a plain
    file. Zip (bank) comes one preset at a time, as rel/member."""
    ext = os.path.splitext(rel)[1].lower()
    bank = ext == ".vitalbank"
    try:
        if not bank:
            with open(path, "rb") as f:
                # these three formats.read() takes as themselves, also with 'PK'
                bank = f.read(2) == b"PK" and ext not in (EXT, ".fxp", ".vital")
        if bank:
            named = ext == ".vitalbank"  # else some zip: say nothing when odd
            try:
                for member, base, data in formats.bank_members(path):
                    try:
                        p = formats._vital(base, data)
                    except (ValueError, RuntimeError) as e:  # RuntimeError: deep JSON
                        if not named:
                            continue
                        p = ValueError(str(e))
                    yield rel + "/" + member, p
            except ValueError:
                if named:
                    raise
            return
        if os.path.getsize(path) > PRESET_MAX:
            if ext in (EXT, ".fxp", ".vital", ".h2p"):
                yield rel, ValueError("too big to be a preset")
            return
        for p in formats.read(path, rel):
            yield rel, p
    except (OSError, ValueError) as e:
        yield rel, ValueError(str(e))


def pe_machine(path):
    """Of a Windows program: 0x8664 = x86_64. 0 = cannot be read."""
    try:
        with open(path, "rb") as f:
            head = f.read(64)
            if len(head) < 64 or head[:2] != b"MZ":
                return 0
            f.seek(struct.unpack("<I", head[60:])[0])
            pe = f.read(6)
            return struct.unpack("<H", pe[4:])[0] if len(pe) == 6 and pe[:4] == b"PE\0\0" else 0
    except OSError:
        return 0


def windows_system(path):
    """Cannot be read: windows. The look into the plugin says more."""
    return {0: "windows", 0x8664: "windows", 0xaa64: "other"}.get(pe_machine(path), "windows32")


def windows_bundle(contents, arches):
    """Contents of a bundle, and its *-win folders."""
    by_name = {a.lower(): a for a in arches}
    if "x86_64-win" in by_name:
        folder = os.path.join(contents, by_name["x86_64-win"])
        files = [os.path.join(folder, n) for n in sorted(os.listdir(folder)) if is_vst3(n)]
        files = [f for f in files if stat.S_ISREG(os.lstat(f).st_mode)]
        return windows_system(files[0]) if files else "windows"
    return "windows32" if "x86-win" in by_name else "other"


def bundle_system(path):
    def inside(*sub):
        return os.path.join(path, "Contents", *sub)
    linux = inside("x86_64-linux")
    if os.path.isdir(linux) and any(n.endswith(".so") for n in os.listdir(linux)):
        return "linux"
    if os.path.isdir(inside("MacOS")):
        return "mac"
    arches = os.listdir(inside()) if os.path.isdir(inside()) else []
    arches = [a for a in arches if a.lower().endswith("-win") and os.path.isdir(inside(a))]
    return windows_bundle(inside(), arches) if arches else "other"


def is_program(path):
    with open(path, "rb") as f:
        head = f.read(8)
    return head[:2] == b"MZ" or head == b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1"  # .exe, .msi


def is_vst3(name):
    return len(name) > 5 and name.lower().endswith(".vst3")


def scan(top):
    need_folder(top)
    bundles, installers, class_ids = [], [], set()
    presets = unknown = 0

    def bundle(path, system):
        bundles.append({"path": path, "name": os.path.splitext(os.path.basename(path))[0],
                        "system": system})

    inside = []  # bundle folders, with end slash
    for folder, subs, names in os.walk(top):
        subs.sort()
        within = (folder + os.sep).startswith(tuple(inside))
        # root is never one (/data/.vst3), nor a folder named just '.vst3'
        if not within and folder != top and is_vst3(os.path.basename(folder)):
            bundle(folder, bundle_system(folder))
            inside.append(folder + os.sep)
            within = True
        for name in sorted(names):
            path = os.path.join(folder, name)
            if name.startswith("._") or not stat.S_ISREG(os.lstat(path).st_mode):
                continue
            if not within and is_vst3(name):
                bundle(path, windows_system(path))  # one-file plugin: Windows way
                continue
            if not within and name.lower().endswith((".exe", ".msi")) and is_program(path):
                installers.append(path)
                continue
            found = 0
            for _, p in presets_in(path, os.path.relpath(path, top)):
                if not isinstance(p, ValueError):
                    found += 1
                    class_ids.add(p.class_id)
            presets += found
            unknown += not found and not within
    return {"bundles": bundles, "installers": installers, "presets": presets,
            "class_ids": sorted(class_ids), "unknown": unknown}


def convert(top, out, glob=None, known=None, max_bytes=MAX_BYTES, max_files=MAX_FILES):
    """Limits are for what this run writes. On any stop it takes that away."""
    need_folder(top)
    have = set()
    if known:
        with open(known, encoding="utf-8") as f:
            have = {line.strip() for line in f}
    wanted = matcher([glob] if glob else None)
    old, in_known = frozenset(have), {}  # class id -> digests from the known file
    used, made, bad, same_ids = {}, [], [], {}
    total, new_files, new_folders = 0, [], []
    try:
        with Calm() as calm:
            for rel, path in files_under(top):
                if not wanted(rel) or os.path.basename(rel).startswith("._"):
                    continue
                for name, p in presets_in(path, rel):
                    if isinstance(p, ValueError):
                        bad.append({"file": name, "why": str(p)})
                        continue
                    d = formats.digest(p)
                    if d in have:
                        same_ids[p.class_id] = same_ids.get(p.class_id, 0) + 1
                        if d in old:
                            in_known.setdefault(p.class_id, set()).add(d)
                        continue
                    have.add(d)
                    data = None
                    if name == rel:  # plain file
                        with open(path, "rb") as f:
                            if f.read(4) == b"VST3":
                                data = b"VST3" + f.read()  # ready preset: as is
                    data = data or formats.vstpreset(p)
                    total += len(data)
                    if len(made) >= max_files:
                        raise JobError("There are too many presets.")
                    if total > max_bytes:
                        raise JobError("The presets are too big in total.")
                    folder = os.path.join(out, p.class_id)
                    if p.class_id not in used:
                        for need in (out, folder):
                            if not os.path.isdir(need):
                                os.makedirs(need)
                                new_folders.append(need)
                        used[p.class_id] = {n.casefold() for n in os.listdir(folder)}
                    target = os.path.join(folder, formats.file_name(p, used[p.class_id]))
                    with open(target, "xb") as f:
                        new_files.append(target)
                        calm.write(f, [data])
                    made.append({"file": target, "class_id": p.class_id, "digest": d})
    except BaseException:
        for target in new_files:
            os.unlink(target)
        for folder in reversed(new_folders):
            try:
                os.rmdir(folder)
            except OSError:
                pass  # not empty: not all ours
        raise
    return {"made": made, "same": sum(same_ids.values()), "same_ids": same_ids,
            "known": {c: sorted(ds) for c, ds in in_known.items()}, "bad": bad}


def digests(top):
    out = {}
    for rel, path in files_under(top):
        if not rel.lower().endswith(EXT) or os.path.getsize(path) > PRESET_MAX:
            continue
        try:
            with open(path, "rb") as f:
                class_id, comp = formats.split(f.read())
        except (OSError, ValueError, struct.error):
            continue
        out.setdefault(formats.digest(formats.Preset(class_id, "", "", comp, b"")), path)
    return {"digests": out}


def originals(top, out, beside=()):
    """Writes the maker's own format of the presets in top: out/1, out/2, ... with "to", the path
    that each should get. Those that a folder of beside has already: only where."""
    need_folder(top)
    there = {}  # digest -> path
    for folder in beside:
        for rel, path in files_under(folder):
            if rel.lower().endswith((".vital", ".fxp", ".vpreset")):
                for _, p in presets_in(path, rel):
                    if not isinstance(p, ValueError):
                        there.setdefault(formats.digest(p), path)
    os.mkdir(out)
    made, have, total, used = [], [], 0, set()
    with Calm() as calm:
        for rel, path in files_under(top):
            if not rel.lower().endswith(EXT) or os.path.getsize(path) > PRESET_MAX:
                continue
            try:
                with open(path, "rb") as f:
                    class_id, comp = formats.split(f.read())
            except (OSError, ValueError, struct.error):
                continue
            d = formats.digest(formats.Preset(class_id, "", "", comp, b""))
            if d in there:
                have.append({"file": rel, "path": there[d]})
                continue
            got = formats.original(class_id, comp, os.path.basename(rel))
            if not got:
                continue
            parts, data = got
            to = "/".join(parts)
            if to.casefold() in used:
                continue
            used.add(to.casefold())
            total += len(data)
            if total > MAX_BYTES or len(made) >= MAX_FILES:
                raise JobError("There are too many presets.")
            name = str(len(made) + 1)
            with open(os.path.join(out, name), "xb") as f:
                calm.write(f, [data])
            made.append({"file": rel, "name": name, "to": to})
    return {"made": made, "there": have}


# ---- IBStream, for setState ----

_V, _I32, _I64 = ctypes.c_void_p, ctypes.c_int32, ctypes.c_int64


class Stream:
    """Read-only IBStream over bytes. .ptr goes to the plugin."""

    def __init__(self):
        self.data, self.pos = b"", 0

        def query(_s, _iid, out):
            out[0] = None
            return -1  # kNoInterface

        def count(_s):
            return 1  # we own it

        def read(_s, buf, n, got):
            if n < 0:
                return 1
            part = self.data[self.pos:self.pos + n]
            ctypes.memmove(buf, part, len(part))
            self.pos += len(part)
            if got:
                got[0] = len(part)
            return 0

        def write(_s, _buf, _n, _done):
            return 1

        def seek(_s, to, mode, result):
            if mode not in (0, 1, 2):
                return 1
            to += (0, self.pos, len(self.data))[mode]
            if to < 0:
                return 1
            self.pos = to
            if result:
                result[0] = to
            return 0

        def tell(_s, result):
            result[0] = self.pos
            return 0

        pi32, pi64 = ctypes.POINTER(_I32), ctypes.POINTER(_I64)
        ref = ctypes.CFUNCTYPE(ctypes.c_uint32, _V)
        rw = ctypes.CFUNCTYPE(_I32, _V, _V, _I32, pi32)
        self.calls = [
            ctypes.CFUNCTYPE(_I32, _V, _V, ctypes.POINTER(_V))(query),
            ref(count), ref(count), rw(read), rw(write),
            ctypes.CFUNCTYPE(_I32, _V, _I64, _I32, pi64)(seek),
            ctypes.CFUNCTYPE(_I32, _V, pi64)(tell),
        ]
        self.table = (_V * 7)(*[ctypes.cast(f, _V) for f in self.calls])
        self.object = _V(ctypes.addressof(self.table))
        self.ptr = ctypes.addressof(self.object)

    def set(self, data):
        self.data, self.pos = data, 0


# ---- try: child ----

def plugin_info():
    """Lazy: only try needs it."""
    for folder in (HERE, os.path.join(HERE, os.pardir, os.pardir, "pluginracks")):
        if os.path.isfile(os.path.join(folder, "plugin_info.py")):
            sys.path.insert(0, folder)
            break
    import plugin_info
    return plugin_info


def plugin_loader(bundle, class_id):
    """load(state) -> setState result, on one component of the plugin."""
    pi = plugin_info()
    factory = pi.open_factory(bundle)
    host = pi.make_host()
    infos = [i for _, i in pi.audio_classes(factory) if bytes(i.cid).hex().upper() == class_id.upper()]
    if not infos:
        raise JobError("the plugin has no class %s" % class_id)
    comp = _V()
    res = pi.method(factory, 6, _I32, ctypes.c_char_p, ctypes.c_char_p, pi.c_void_pp)(
        bytes(infos[0].cid), pi.IID_ICOMPONENT, ctypes.byref(comp))
    if res != 0 or not comp.value:
        raise JobError("createInstance failed: %d" % res)
    pi.method(comp, 3, _I32, _V)(host)  # initialize
    set_state = pi.method(comp, 12, _I32, _V)
    stream = Stream()

    def load(state):
        stream.set(state)
        return set_state(stream.ptr)
    return load


def serve(top, make_loader):
    """Child side. File list on stdin, one JSON line per event on real stdout."""
    real = os.dup(1)
    os.dup2(2, 1)  # plugins print

    def say(event):
        data = (json.dumps(event) + "\n").encode()
        while data:
            data = data[os.write(real, data):]

    try:
        try:
            ctypes.CDLL(None).prctl(1, signal.SIGKILL)  # die with parent (Linux)
        except (OSError, AttributeError):
            pass
        files = json.loads(sys.stdin.buffer.read())
        load = make_loader()
        say({"ready": True})
        for rel in files:
            say({"file": rel})
            try:
                with open(os.path.join(top, rel), "rb") as f:
                    _, state = formats.split(f.read())
                code = load(state)
                why = "refused (%d)" % code if code != 0 else ""
            except (OSError, ValueError) as e:
                why = str(e)
            say({"why": why})
        say({"done": True})
    except BaseException as e:
        say({"fatal": str(e) or type(e).__name__})
    os._exit(0)  # do not run plugin destructors


# ---- try: parent ----

def events(child, stall):
    """Child's lines as dicts. Ends on exit; TimeoutError on silence."""
    fd = child.stdout.fileno()
    buf = b""
    with selectors.DefaultSelector() as sel:
        sel.register(fd, selectors.EVENT_READ)
        while True:
            end = time.monotonic() + stall
            while b"\n" not in buf:
                left = end - time.monotonic()
                if left <= 0 or not sel.select(left):
                    raise TimeoutError
                part = os.read(fd, CHUNK)
                if not part or len(buf) > HEADER_MAX:
                    return
                buf += part
            line, buf = buf.split(b"\n", 1)
            yield json.loads(line)


def try_presets(top, command, stall=STALL, max_deaths=MAX_DEATHS, alone=False):
    """Run command as child over all presets under top (see serve). A file
    that kills or stalls it is bad; a new child goes on after it.
    alone: kill only the child, not what it started."""
    need_folder(top)
    files = [rel for rel, _ in files_under(top) if rel.lower().endswith(EXT)]
    files.sort(key=lambda rel: (os.path.basename(rel), rel))
    ok, bad, deaths, at = 0, [], 0, 0
    while at < len(files):
        child = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                 start_new_session=True)
        current, ready, done, how = None, False, False, "the plugin crashed on it"
        try:
            try:
                child.stdin.write(json.dumps(files[at:]).encode())
                child.stdin.close()
            except BrokenPipeError:
                pass
            for e in events(child, stall):
                if "fatal" in e:
                    raise JobError("The presets cannot be tried: the plugin did not load: %s." % e["fatal"])
                if "ready" in e:
                    ready = True
                elif "file" in e:
                    current = e["file"]
                elif "why" in e and current is not None:
                    if e["why"]:
                        bad.append({"file": current, "why": e["why"]})
                    else:
                        ok += 1
                    current, at = None, at + 1
                elif "done" in e:
                    done = True
                    break
        except TimeoutError:
            how = "the plugin did not answer in %d seconds" % stall
        finally:
            try:
                (os.kill if alone else os.killpg)(child.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
            child.wait()
            child.stdout.close()
        if done:
            break
        if not ready:  # no file to blame, a new child would do the same
            raise JobError("The presets cannot be tried: the plugin stops while it loads.")
        deaths += 1
        if current is not None:
            bad.append({"file": current, "why": how})
            at += 1
        if deaths > max_deaths:
            raise JobError("The plugin stopped more than %d times while presets were tried." % max_deaths)
    return {"ok": ok, "bad": bad}


def try_bundle(bundle, class_id, top):
    # Windows plugin, ours or one that the user made with yabridge: Wine's own programs can be in the group, and Live's plugins can use them by now
    alone = any(os.path.exists(os.path.join(bundle, "Contents", name)) for name in ("push-hack-windows", "x86_64-win"))
    return try_presets(top, [sys.executable, os.path.abspath(__file__), "_try", bundle, class_id, top], alone=alone)


# ---- command line ----

class Arguments(argparse.ArgumentParser):
    def error(self, message):
        raise JobError("Wrong arguments: %s." % message)


def parse(argv):
    parser = Arguments(prog="plugin_job.py", add_help=False)
    commands = parser.add_subparsers(dest="command", required=True)

    def command(name, *names):
        c = commands.add_parser(name, add_help=False)
        for n in names:
            c.add_argument(n)
        return c

    c = command("unpack", "archive", "dir")
    c.add_argument("--only", action="append")
    c.add_argument("--max-bytes", type=int, default=MAX_BYTES)
    c.add_argument("--max-files", type=int, default=MAX_FILES)
    command("scan", "dir")
    c = command("convert", "dir", "out")
    c.add_argument("--glob")
    c.add_argument("--known")
    c.add_argument("--max-bytes", type=int, default=MAX_BYTES)
    c.add_argument("--max-files", type=int, default=MAX_FILES)
    command("digests", "dir")
    c = command("originals", "dir", "out")
    c.add_argument("--beside", action="append", default=[])
    command("try", "bundle", "class_id", "dir")
    return parser.parse_args(argv)


def run(a):
    if a.command == "unpack":
        return unpack(a.archive, a.dir, a.only, a.max_bytes, a.max_files)
    if a.command == "scan":
        return scan(a.dir)
    if a.command == "convert":
        return convert(a.dir, a.out, a.glob, a.known, a.max_bytes, a.max_files)
    if a.command == "digests":
        return digests(a.dir)
    if a.command == "originals":
        return originals(a.dir, a.out, a.beside)
    return try_bundle(a.bundle, a.class_id, a.dir)


def set_limit():
    """As in plugin_info.py. The child that tries presets sets its own: an alarm
    does not go through fork, and PR_SET_PDEATHSIG is Linux only."""
    limit = int(os.environ.get("PUSH_HACK_LIMIT") or 0)
    if limit > 0:
        signal.signal(signal.SIGALRM, signal.SIG_DFL)
        signal.alarm(limit)


def main(argv):
    set_limit()
    if argv[:1] == ["_try"] and len(argv) == 4:  # hidden: the child
        bundle, class_id, top = argv[1:]
        serve(top, lambda: plugin_loader(bundle, class_id))
    try:
        result, code = run(parse(argv)), 0
    except JobError as e:
        result, code = {"error": str(e)}, 1
    except MemoryError:
        result, code = {"error": "There is not enough memory for this job."}, 1
    except Exception as e:
        result, code = {"error": "The job failed: %s." % (str(e) or type(e).__name__)}, 1
    print(json.dumps(result), flush=True)
    return code


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
