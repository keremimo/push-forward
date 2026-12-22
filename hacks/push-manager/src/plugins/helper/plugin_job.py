#!/usr/bin/env python3
"""Plugin install helper. Stdlib only, Python 3.10. Input is untrusted.

    unpack <archive> <dir> [--only GLOB]... [--max-bytes N] [--max-files N]
    scan <dir>
    convert <dir> <out> [--glob G] [--known digests.txt] [--max-bytes N] [--max-files N]
    digests <dir>
    try <bundle> <class_id> <dir>

One JSON line on stdout. Error: {"error": ...}, exit 1.
Sits beside formats.py and plugin_info.py (repo: ../../pluginracks).
"""
import argparse
import ctypes
import json
import lzma
import os
import re
import selectors
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tarfile
import time
import zipfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

import formats

MAX_BYTES = 2 << 30
MAX_FILES = 20000
CHUNK = 1 << 16
XZ_MEMORY = 256 << 20
HEADER_MAX = 1 << 20      # one tar header block (long name, pax)
HEADERS_MAX = 4 << 20     # all header blocks of one member
ZIP_DIRECTORY_MAX = 16 << 20
PRESET_MAX = 64 << 20     # bigger is no preset (banks aside)
MAX_DEPTH = 32            # path parts; rmtree of clean-up recurses
STALL = 10.0
MAX_DEATHS = 20
EXT = formats.EXT


class JobError(Exception):
    pass


# ---- names and files ----

def parts_of(name):
    """Archive member name -> safe path parts. JobError when it could escape."""
    parts = name.split("/")
    if name.startswith("/") or ".." in parts or "\0" in name:
        raise JobError("The archive holds an unsafe path: %s" % name[:200])
    parts = [p for p in parts if p not in ("", ".")]
    if len(parts) > MAX_DEPTH:
        raise JobError("The archive holds a path that is too deep: %s" % name[:200])
    return parts


def junk(parts):
    return "__MACOSX" in parts or parts[-1].startswith("._")


def matcher(globs):
    """globs -> test(relative path). '**' crosses folders, '*' and '?' don't."""
    if not globs:
        return lambda name: True
    tokens = {"**/": "(?:.*/)?", "**": ".*", "*": "[^/]*", "?": "[^/]"}
    res = [re.compile("".join(tokens.get(t) or re.escape(t)
                              for t in re.findall(r"\*\*/|\*\*|.", g, re.S)), re.S)
           for g in globs]
    return lambda name: any(r.fullmatch(name) for r in res)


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


# ---- unpack ----

class Out:
    """Writes into empty folder. Counts real bytes. Never follows a link."""

    def __init__(self, top, only, max_bytes, max_files):
        self.top, self.max_bytes, self.max_files = top, max_bytes, max_files
        self.wanted = matcher(only)
        self.files = self.folders = self.bytes = 0

    def folder(self, parts):
        path = self.top
        for part in parts:
            path = os.path.join(path, part)
            try:
                os.mkdir(path)
            except FileExistsError:
                if not stat.S_ISDIR(os.lstat(path).st_mode):
                    raise JobError("The archive uses a name as file and as folder: %s" % part)
                continue
            os.chmod(path, 0o755)
            self.folders += 1
            if self.folders > self.max_files:
                raise JobError("The archive holds too many folders.")
        return path

    def add(self, name, is_folder, executable, chunks):
        """One member. chunks: iterator of its content, not touched when skipped."""
        parts = parts_of(name)
        if not parts:
            if is_folder:
                return
            raise JobError("The archive holds a file with no name.")
        if junk(parts) or not self.wanted("/".join(parts)):
            return
        if is_folder:
            self.folder(parts)
            return
        self.files += 1
        if self.files > self.max_files:
            raise JobError("The archive holds too many files.")
        path = os.path.join(self.folder(parts[:-1]), parts[-1])
        try:
            fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o600)
        except FileExistsError:
            raise JobError("The archive lists a name twice: %s" % name[:200])
        with os.fdopen(fd, "wb") as f:
            os.fchmod(fd, 0o755 if executable else 0o644)
            for chunk in chunks:
                self.bytes += len(chunk)
                if self.bytes > self.max_bytes:
                    raise JobError("The unpacked files are too big.")
                f.write(chunk)


class Slice:
    """Next `size` bytes of a file (.deb member)."""

    def __init__(self, f, size):
        self.f, self.left = f, size

    def read(self, n):
        data = self.f.read(min(n, self.left))
        self.left -= len(data)
        return data


class Unzipped:
    """Forward-only reader for tarfile over plain, gzip or xz. Output is
    capped per step; header reads are capped, tarfile holds those in memory."""

    def __init__(self, raw):
        self.raw = raw
        head = raw.read(6)
        self.pending = head  # input read but not used
        self.kind = "xz" if head == b"\xfd7zXZ\0" else "gz" if head[:2] == b"\x1f\x8b" else ""
        self.d = self._new()
        self.buf = b""
        self.pos = 0
        self.budget = HEADERS_MAX

    def _new(self):
        if self.kind == "xz":
            return lzma.LZMADecompressor(lzma.FORMAT_XZ, memlimit=XZ_MEMORY)
        return zlib.decompressobj(31) if self.kind == "gz" else None

    def _input(self):
        data, self.pending = self.pending, b""
        return data or self.raw.read(CHUNK)

    def _more(self):
        """Up to CHUNK bytes of content, b'' at end."""
        if not self.kind:
            return self._input()
        while True:
            if self.d.eof:
                # another stream may follow; anything else is padding
                rest = self.d.unused_data + self.pending
                rest += self.raw.read(CHUNK) if len(rest) < 6 else b""
                magic = b"\xfd7zXZ\0" if self.kind == "xz" else b"\x1f\x8b"
                if not rest.startswith(magic):
                    return b""
                self.d, self.pending = self._new(), rest
            if self.kind == "xz":
                data = self._input() if self.d.needs_input else b""
                starved = self.d.needs_input and not data
            else:
                data = self.d.unconsumed_tail or self._input()
                starved = not data
            out = self.d.decompress(data, CHUNK)
            if out:
                return out
            if starved and not self.d.eof:
                raise JobError("The archive is cut short.")

    def _take(self, n):
        if not self.buf:
            self.buf = self._more()
        data, self.buf = self.buf[:n], self.buf[n:]
        self.pos += len(data)
        return data

    def read(self, n):
        """Header read by tarfile."""
        self.budget -= n
        if n < 0 or n > HEADER_MAX or self.budget < 0:
            raise JobError("The archive has a header that is too big.")
        return self.data(n)

    def data(self, n):
        out = bytearray()
        while len(out) < n:
            part = self._take(n - len(out))
            if not part:
                break
            out += part
        return bytes(out)

    def tell(self):
        return self.pos

    def seek(self, to):
        if to < self.pos:
            raise JobError("The archive is damaged.")
        while self.pos < to:
            if not self._take(min(to - self.pos, CHUNK)):
                raise JobError("The archive is cut short.")


def tar_member(stream, m):
    stream.seek(m.offset_data)
    left = m.size
    while left:
        chunk = stream.data(min(left, CHUNK))
        if not chunk:
            raise JobError("The archive is cut short.")
        left -= len(chunk)
        yield chunk


def unpack_tar(f, out):
    stream = Unzipped(f)
    with tarfile.TarFile(fileobj=stream, mode="r", encoding="utf-8") as t:
        while True:
            stream.budget = HEADERS_MAX
            m = t.next()
            if m is None:
                break
            t.members.clear()  # tarfile keeps all of them
            if len(t.pax_headers) > 100:
                raise JobError("The archive has a header that is too big.")
            if not (m.isreg() or m.isdir()) or m.sparse is not None or m.size < 0:
                raise JobError("The archive holds a link or special file: %s" % m.name[:200])
            out.add(m.name, m.isdir(), m.mode & 0o100, tar_member(stream, m))
    # read to the end: xz and gzip check their sums there
    while stream._take(CHUNK):
        pass


def zip_member(z, info):
    with z.open(info) as f:
        while True:
            chunk = f.read(CHUNK)  # zipfile caps deflate output per call
            if not chunk:
                return
            yield chunk


def unpack_zip(f, out):
    end = zipfile._EndRecData(f)  # size of directory, before zipfile loads it all
    if not end or end[zipfile._ECD_SIZE] > ZIP_DIRECTORY_MAX:
        raise JobError("The zip file is damaged or lists too many files.")
    with zipfile.ZipFile(f) as z:
        infos = z.infolist()
        # whole list first: nothing gets written from a bad archive
        for i in infos:
            parts_of(i.filename)
            kind = stat.S_IFMT(i.external_attr >> 16)
            if kind not in (0, stat.S_IFREG, stat.S_IFDIR):
                raise JobError("The archive holds a link or special file: %s" % i.filename[:200])
            if i.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
                raise JobError("The zip file uses a compression that is not supported.")
            if i.flag_bits & 1:
                raise JobError("The zip file has a password.")
        for i in infos:
            out.add(i.filename, i.is_dir(), (i.external_attr >> 16) & 0o100, zip_member(z, i))


def deb_data(f, size):
    """data.tar* member of a .deb (an ar file)."""
    at = 8
    for _ in range(64):
        f.seek(at)
        head = f.read(60)
        if len(head) < 60:
            break
        name = head[:16].decode("ascii", "replace").rstrip(" ").rstrip("/")
        length = head[48:58].decode("ascii", "replace").strip()
        if head[58:] != b"`\n" or not length.isdecimal() or at + 60 + int(length) > size:
            raise JobError("The .deb file is damaged.")
        if name.startswith("data.tar"):
            if name not in ("data.tar", "data.tar.gz", "data.tar.xz"):
                raise JobError("This .deb holds %s, which Push cannot unpack." % name)
            return Slice(f, int(length))
        at += 60 + int(length) + (int(length) & 1)
    raise JobError("The .deb file has no data part.")


def clear(top, remove_top):
    if remove_top:
        shutil.rmtree(top, ignore_errors=True)
        return
    for e in list(os.scandir(top)):
        if e.is_dir(follow_symlinks=False):
            shutil.rmtree(e.path, ignore_errors=True)
        else:
            os.unlink(e.path)


def unpack(archive, top, only=None, max_bytes=MAX_BYTES, max_files=MAX_FILES):
    made = not os.path.lexists(top)
    if not made and (os.path.islink(top) or not os.path.isdir(top) or os.listdir(top)):
        raise JobError("The target must be an empty folder.")  # else clean-up would eat it
    with open(archive, "rb") as f:
        head = f.read(512)
        if made:
            os.makedirs(top)
        out = Out(top, only, max_bytes, max_files)
        try:
            f.seek(0)
            if head.startswith((b"PK\x03\x04", b"PK\x05\x06")):
                unpack_zip(f, out)
            elif head.startswith(b"!<arch>\n"):
                unpack_tar(deb_data(f, os.fstat(f.fileno()).st_size), out)
            elif head.startswith((b"\xfd7zXZ\0", b"\x1f\x8b")) or head[257:262] == b"ustar":
                unpack_tar(f, out)
            else:
                raise JobError("This is not a zip, tar.gz, tar.xz or deb file.")
        except BaseException as e:
            clear(top, made)
            if isinstance(e, lzma.LZMAError) and "emory" in str(e):
                raise JobError("The archive needs too much memory to unpack.")
            if isinstance(e, (lzma.LZMAError, zlib.error, tarfile.TarError, zipfile.BadZipFile)):
                raise JobError("The archive is damaged: %s" % e)
            if isinstance(e, RecursionError):  # tarfile recurses over header chains
                raise JobError("The archive has too many headers in a row.")
            raise
    return {"files": out.files, "bytes": out.bytes}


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


def bundle_system(path):
    def inside(*sub):
        return os.path.join(path, "Contents", *sub)
    linux = inside("x86_64-linux")
    if os.path.isdir(linux) and any(n.endswith(".so") for n in os.listdir(linux)):
        return "linux"
    if os.path.isdir(inside("MacOS")):
        return "mac"
    arches = os.listdir(inside()) if os.path.isdir(inside()) else []
    if any(a.lower().endswith("-win") and os.path.isdir(inside(a)) for a in arches):
        return "windows"
    return "other"


def is_vst3(name):
    return len(name) > 5 and name.lower().endswith(".vst3")


def scan(top):
    need_folder(top)
    bundles, class_ids = [], set()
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
                bundle(path, "windows")  # one-file plugin: Windows way
                continue
            found = 0
            for _, p in presets_in(path, os.path.relpath(path, top)):
                if not isinstance(p, ValueError):
                    found += 1
                    class_ids.add(p.class_id)
            presets += found
            unknown += not found and not within
    return {"bundles": bundles, "presets": presets, "class_ids": sorted(class_ids), "unknown": unknown}


def convert(top, out, glob=None, known=None, max_bytes=MAX_BYTES, max_files=MAX_FILES):
    """Limits are for what this run writes. On any stop it takes that away."""
    need_folder(top)
    have = set()
    if known:
        with open(known, encoding="utf-8") as f:
            have = {line.strip() for line in f}
    wanted = matcher([glob] if glob else None)
    used, made, bad, same = {}, [], [], 0
    total, new_files, new_folders = 0, [], []
    try:
        for rel, path in files_under(top):
            if not wanted(rel) or os.path.basename(rel).startswith("._"):
                continue
            for name, p in presets_in(path, rel):
                if isinstance(p, ValueError):
                    bad.append({"file": name, "why": str(p)})
                    continue
                d = formats.digest(p)
                if d in have:
                    same += 1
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
                    f.write(data)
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
    return {"made": made, "same": same, "bad": bad}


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


def try_presets(top, command, stall=STALL, max_deaths=MAX_DEATHS):
    """Run command as child over all presets under top (see serve). A file
    that kills or stalls it is bad; a new child goes on after it."""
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
                os.killpg(child.pid, signal.SIGKILL)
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
    return try_presets(top, [sys.executable, os.path.abspath(__file__), "_try", bundle, class_id, top])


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
    return try_bundle(a.bundle, a.class_id, a.dir)


def main(argv):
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
