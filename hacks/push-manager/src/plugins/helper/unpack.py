"""Unpack .zip, .tar.gz, .tar.xz, .tar, .deb. Input is untrusted. Stdlib only.

unpack(archive, dir, only, max_bytes, max_files) -> {"files": n, "bytes": n}.
Regular files and folders only. On any refusal nothing is left.
"""
import collections
import ctypes
import errno
import lzma
import os
import re
import shutil
import stat
import tarfile
import zipfile
import zlib

from formats import zip_list_fits

MAX_BYTES = 2 << 30
MAX_FILES = 20000
CHUNK = 1 << 16
XZ_MEMORY = 256 << 20
HEADER_MAX = 1 << 20      # one tar header block (long name, pax)
HEADERS_MAX = 4 << 20     # all header blocks of one member
ZIP_DIRECTORY_MAX = 16 << 20
MAX_DEPTH = 32            # path parts; rmtree of clean-up recurses
PART = 4 << 20            # so much goes to the disk at once
OPEN = 64                 # small files on their way, each one is open


class JobError(Exception):
    pass


# ---- names ----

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


# ---- to the disk ----

def _sync_file_range():
    """fd, from, length, flags. None: not Linux."""
    call = getattr(ctypes.CDLL(None, use_errno=True), "sync_file_range", None)
    if call:
        call.argtypes = ctypes.c_int, ctypes.c_int64, ctypes.c_int64, ctypes.c_uint
    return call


class Calm:
    """Live records to this disk. The kernel would keep all we write and then write it at once, and Live
    waits. So: one part on its way, one that fills. Only our own bytes. Never sync, syncfs or fsync here:
    those close the journal, with data of others in it, and Live waits for that. No promise after a power
    cut: who gives a file its real name syncs it.
    with Calm() as calm: at the end all is written."""
    START, WAIT = 2, 1 | 2 | 4  # SYNC_FILE_RANGE_...
    call = staticmethod(_sync_file_range())

    def __init__(self):
        self.out, self.bytes = collections.deque(), 0

    def _range(self, part, flags):
        while self.call and self.call(*part, flags):
            e = ctypes.get_errno()
            if e != errno.EINTR:
                raise OSError(e, os.strerror(e))

    def write(self, f, chunks):
        """All chunks to f, a new file."""
        begun = at = 0
        for chunk in chunks:
            f.write(chunk)
            at += len(chunk)
            if at - begun >= PART:
                self._start(f, begun, at)
                begun = at
        self._start(f, begun, at)

    def _start(self, f, begin, end):
        if begin == end:
            return  # length 0 would be all of the file
        f.flush()
        part = os.dup(f.fileno()), begin, end - begin
        self.out.append(part)
        self.bytes += part[2]
        self._range(part, self.START)
        while self.bytes > PART and len(self.out) > 1 or len(self.out) > OPEN:
            self._wait()

    def _wait(self):
        try:
            self._range(self.out[0], self.WAIT)
        finally:
            self._drop()

    def _drop(self):
        fd, _, size = self.out.popleft()
        self.bytes -= size
        os.close(fd)

    def __enter__(self):
        return self

    def __exit__(self, kind, *_):
        try:
            while self.out and kind is None:
                self._wait()
        finally:
            while self.out:
                self._drop()


# ---- unpack ----

class Out:
    """Writes into empty folder. Counts real bytes. Never follows a link."""

    def __init__(self, top, only, max_bytes, max_files, calm):
        self.calm = calm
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
            self.calm.write(f, self._counted(chunks))

    def _counted(self, chunks):
        for chunk in chunks:
            self.bytes += len(chunk)
            if self.bytes > self.max_bytes:
                raise JobError("The unpacked files are too big for the free space.")
            yield chunk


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
    if not zip_list_fits(f, ZIP_DIRECTORY_MAX):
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
        try:
            with Calm() as calm:
                out = Out(top, only, max_bytes, max_files, calm)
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
