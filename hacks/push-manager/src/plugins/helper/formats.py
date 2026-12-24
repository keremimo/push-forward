"""Plugin preset formats -> .vstpreset. Stdlib only, Python 3.10.

  .fxp (Surge XT)  'CcnK' header, 60 bytes, then patch chunk 'sub3' + xml size +
                   XML + tail. Comp state = chunk + JUCE end mark.
  .vital           JSON, one preset. Comp state = 'VstW', 8, 1, 0 (big-endian),
                   VST2 bank 'CcnK' 'FBCh' 'Vita', then JSON + zero + end mark.
  .vitalbank       zip of .vital files.
  .h2p (Diva)      text. Comp state = '#pgm=<file>.h2p' line + text. Cont = Comp.
  .vpreset         XML text (Valhalla Supermassive). Comp state = 'VC2!' + size (little-endian, with
                   end zero) + the element without the <?xml?> line + zero.
  .vstpreset       'VST3', version 1, class ID as 32 ASCII hex digits, offset of
                   chunk list, chunks 'Comp', 'Cont', 'Info' (MetaInfo XML), list.
"""
import collections
import hashlib
import json
import os
import re
import struct
import zipfile
from xml.etree import ElementTree

# class_id: 32 upper-case hex digits. comp: state bytes. info: MetaInfo XML
Preset = collections.namedtuple("Preset", "class_id style name comp info")

SURGE_XT_CLASS_ID = "ABCDEF019182FAEB566D624153675854"
VITAL_CLASS_ID = "56535456697461766974616C00000000"
DIVA_CLASS_ID = "D39D5B69D6AF42FA1234567844695661"
SUPERMASSIVE_CLASS_ID = "565354734D617376616C68616C6C6173"
VITAL_VERSION = 0x00010505
JUCE_END_MARK = bytes(16) + b"JUCEPrivateData"
EXT = ".vstpreset"
# .vitalbank limits: Push has little memory
BANK_MAX_MEMBER = 64 << 20
BANK_MAX_TOTAL = 1 << 30
BANK_MAX_MEMBERS = 5000
BANK_MAX_DIRECTORY = 1 << 20


def _info_xml(category, plugin, vendor):
    attrs = (("MediaType", "VstPreset"), ("PlugInCategory", category), ("plugtype", category),
             ("PlugInName", plugin), ("plugname", plugin), ("PlugInVendor", vendor))
    return ("<?xml version='1.0' encoding='utf-8'?>\n<MetaInfo>" + "".join(
        "<Attribute id='%s' value='%s' type='string' flags='writeProtected'></Attribute>" % a
        for a in attrs) + "</MetaInfo>").encode("utf-8")


SURGE_XT_INFO = _info_xml("Instrument|Synth", "Surge XT", "Surge Synth Team")
VITAL_INFO = _info_xml("Instrument|Synth", "Vital", "Vital Audio")
DIVA_INFO = _info_xml("Instrument|u-he", "Diva", "u-he")
SUPERMASSIVE_INFO = _info_xml("Fx|Reverb", "ValhallaSupermassive", "Valhalla DSP, LLC")


def fxp_chunk(data):
    """Patch chunk inside an .fxp (chunk-type, opaque 'FPCh' file)."""
    if data[:4] != b"CcnK" or data[8:12] != b"FPCh":
        raise ValueError("not an opaque-chunk .fxp")
    (size,) = struct.unpack(">I", data[56:60])
    chunk = data[60:60 + size]
    if len(chunk) != size or chunk[:4] != b"sub3":
        raise ValueError("unexpected patch chunk (no 'sub3' header)")
    return chunk


def patch_name(chunk, fallback):
    """Name from patch XML <meta name=...>, else fallback."""
    (xml_size,) = struct.unpack("<I", chunk[4:8])
    xml = chunk[32:32 + xml_size].decode("utf-8", "replace")
    m = re.search(r'<meta\s+name="([^"]*)"', xml)
    return (m.group(1) if m and m.group(1).strip() else fallback).strip()


def surge_comp(chunk):
    return chunk + JUCE_END_MARK


def vital_parse(data):
    """(JSON bytes, style) of one preset. ValueError when not one."""
    doc = json.loads(data.decode("utf-8"))
    if not isinstance(doc, dict) or not isinstance(doc.get("settings"), dict):
        raise ValueError("no Vital settings in the file")
    return (json.dumps(doc, separators=(",", ":"), ensure_ascii=False).encode("utf-8"),
            str(doc.get("preset_style") or ""))


def vital_comp(text):
    """Vital state for one preset, from its JSON bytes."""
    chunk = text + b"\0" + JUCE_END_MARK
    bank = b"FBCh" + struct.pack(">I", 2) + b"Vita" + struct.pack(">I", VITAL_VERSION)
    bank += bytes(132) + struct.pack(">I", len(chunk)) + chunk
    return b"VstW" + struct.pack(">III", 8, 1, 0) + b"CcnK" + struct.pack(">I", len(bank)) + bank


def zip_list_fits(f, limit):
    """False when f is no zip or its member list is over limit bytes. Ask
    before ZipFile(f): that loads the whole list."""
    end = zipfile._EndRecData(f)
    return bool(end) and end[zipfile._ECD_SIZE] <= limit


def _member(z, name):
    """One zip member, at most BANK_MAX_MEMBER bytes."""
    data = bytearray()
    with z.open(name) as f:
        while True:
            # zipfile caps deflate output per call (bzip2/lzma: no cap, refused earlier)
            part = f.read(min(4096, BANK_MAX_MEMBER + 1 - len(data)))
            if not part:
                return bytes(data)
            data += part
            if len(data) > BANK_MAX_MEMBER:
                raise ValueError("preset in bank too big")


def bank_members(path):
    """Yield (member, file name, bytes) for each preset in a .vitalbank.
    OSError when file won't open, ValueError when damaged or over a limit."""
    with open(path, "rb") as f:
        try:
            if not zip_list_fits(f, BANK_MAX_DIRECTORY):
                raise ValueError("bank damaged or too many files")
            z = zipfile.ZipFile(f)  # read only, nothing unpacked to disk
            infos = z.infolist()
            if any(i.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED) for i in infos):
                raise ValueError("bank uses unsupported compression")
            if (len(infos) > BANK_MAX_MEMBERS
                    or any(i.file_size > BANK_MAX_MEMBER for i in infos)
                    or sum(i.file_size for i in infos) > BANK_MAX_TOTAL):
                raise ValueError("bank too big")
        except Exception as e:
            raise ValueError(str(e) or type(e).__name__) from e
        for m in sorted(z.namelist()):
            base = m.rsplit("/", 1)[-1]
            if base.lower().endswith(".vital") and not base.startswith("._"):
                try:
                    data = _member(z, m)
                except Exception as e:  # each codec has own error type
                    raise ValueError(str(e) or type(e).__name__) from e
                yield m, base, data


def diva_comp(filename, h2p):
    return b"#pgm=" + filename.encode("utf-8") + b"\n" + h2p


def supermassive(data, stem, style):
    """Presets in one .vpreset: [] = of another plugin. ValueError when cut or damaged."""
    xml = re.sub(rb"^(\xef\xbb\xbf)?\s*<\?xml[^>]*\?>", b"", data).strip()
    if not re.match(rb"<ValhallaSupermassive\s", xml):
        return []
    try:
        name = ElementTree.fromstring(xml).get("presetName") or ""  # expat: no files, no net
    except ElementTree.ParseError as e:
        raise ValueError("damaged .vpreset: %s" % e) from e
    comp = b"VC2!" + struct.pack("<I", len(xml) + 1) + xml + b"\0"
    return [Preset(SUPERMASSIVE_CLASS_ID, style, name.strip() or stem, comp, SUPERMASSIVE_INFO)]


def vstpreset(p):
    """.vstpreset bytes. Cont = Comp for Diva state (by content, any class ID), else empty."""
    cont = p.comp if p.comp.startswith(b"#pgm=") else b""
    body = bytearray()
    entries = []
    for cid, payload in ((b"Comp", p.comp), (b"Cont", cont), (b"Info", p.info)):
        entries.append((cid, 48 + len(body), len(payload)))
        body += payload
    out = bytearray(b"VST3")
    out += struct.pack("<I", 1)
    out += p.class_id.encode("ascii")
    out += struct.pack("<Q", 48 + len(body))
    out += body
    out += b"List" + struct.pack("<I", len(entries))
    for cid, off, size in entries:
        out += cid + struct.pack("<QQ", off, size)
    return bytes(out)


def _chunks(data):
    """(class ID, {chunk id: bytes}) of a .vstpreset. ValueError when damaged."""
    if len(data) < 48 or data[:4] != b"VST3":
        raise ValueError("not a .vstpreset")
    class_id = data[8:40].decode("ascii", "replace").upper()
    if not re.fullmatch("[0-9A-F]{32}", class_id):
        raise ValueError("bad class ID")
    (off,) = struct.unpack("<Q", data[40:48])
    if data[off:off + 4] != b"List" or len(data) < off + 8:
        raise ValueError("no chunk list")
    (count,) = struct.unpack("<I", data[off + 4:off + 8])
    if off + 8 + 20 * count > len(data):
        raise ValueError("short chunk list")
    chunks = {}
    for i in range(count):
        cid, at, size = struct.unpack("<4sQQ", data[off + 8 + 20 * i:off + 28 + 20 * i])
        if at + size > len(data):
            raise ValueError("chunk past end of file")
        chunks[cid] = data[at:at + size]
    if b"Comp" not in chunks:
        raise ValueError("no Comp chunk")
    return class_id, chunks


def split(data):
    """(class ID, state) of a ready .vstpreset."""
    class_id, chunks = _chunks(data)
    return class_id, chunks[b"Comp"]


def _vital(filename, data):
    text, style = vital_parse(data)
    return Preset(VITAL_CLASS_ID, style or "Other", os.path.splitext(filename)[0],
                  vital_comp(text), VITAL_INFO)


def _read(path, rel):
    filename = os.path.basename(rel)
    stem, ext = os.path.splitext(filename)
    ext = ext.lower()
    folder = os.path.basename(os.path.dirname(rel))
    with open(path, "rb") as f:
        head = f.read(64)

        def whole():
            f.seek(0)
            return f.read()

        if head[:4] == b"VST3" or ext == EXT:
            try:
                class_id, chunks = _chunks(whole())
            except ValueError:
                if ext == EXT:
                    raise
                return []  # only looks like one
            return [Preset(class_id, "", stem, chunks[b"Comp"], chunks.get(b"Info", b""))]
        if head[:4] == b"CcnK" or ext == ".fxp":
            # whole header, but not Surge: another plugin's .fxp
            if head[:4] == b"CcnK" and (len(head) >= 12 and head[8:12] != b"FPCh" or
                                        len(head) == 64 and head[60:] != b"sub3"):
                return []
            chunk = fxp_chunk(whole())
            return [Preset(SURGE_XT_CLASS_ID, folder or "Patches", patch_name(chunk, stem),
                           surge_comp(chunk), SURGE_XT_INFO)]
        if ext == ".vpreset":
            return supermassive(whole(), stem, folder)
        if ext == ".vital":
            return [_vital(filename, whole())]
        if head[:2] == b"PK" or ext == ".vitalbank":
            try:
                return [_vital(base, data) for _, base, data in bank_members(path)]
            except (ValueError, RuntimeError):  # RuntimeError: deep JSON
                if ext == ".vitalbank":
                    raise
                return []  # some other zip
        if head.lstrip()[:1] == b"{":  # Vital JSON under another name
            try:
                data = whole()
                doc = json.loads(data.decode("utf-8"))
                if "synth_version" not in doc and "preset_style" not in doc:
                    return []
                return [_vital(filename, data)]
            except (ValueError, RuntimeError):
                return []
        if ext == ".h2p" or head.startswith((b"/*@Meta", b"#AM=")):
            data = whole()
            if b"#AM=Diva" not in data or stem.startswith("Click on the sub-directories"):
                return []
            return [Preset(DIVA_CLASS_ID, re.sub(r"^\d+\s+", "", folder), stem,
                           diva_comp(stem + ".h2p", data), DIVA_INFO)]
    return []


def read(path, rel):
    """Presets in one file, by content. rel: path inside pack (gives style).
    [] when unknown, ValueError when damaged."""
    if os.path.basename(rel).startswith("._"):  # macOS junk
        return []
    try:
        return _read(path, rel)
    except (struct.error, RuntimeError) as e:  # RuntimeError: deep JSON
        raise ValueError(str(e)) from e


def safe(text):
    return re.sub(r'[\\/:*?"<>|]+', "-", text).strip(" .") or "patch"


def file_name(p, used):
    """'<Style> - <Preset>.vstpreset', fits 255 bytes, not in used. used holds
    casefolded file names; new one is added."""
    base = "%s - %s" % (p.style, p.name) if p.style else p.name
    base = base.encode("utf-8", "replace").decode("utf-8")  # undecodable disk names
    base = safe(re.sub(r"[\x00-\x1f]+", "-", base))
    n = 1
    while True:
        suffix = " (%d)" % n if n > 1 else ""
        room = min(240, 255 - len(EXT) - len(suffix))
        stem = base.encode("utf-8")[:room].decode("utf-8", "ignore").rstrip(" .")
        name = (stem or "patch") + suffix + EXT
        if name.casefold() not in used:
            used.add(name.casefold())
            return name
        n += 1


def original(class_id, comp, file):
    """(path parts, bytes) of the maker's own format, for the plugin's own browser. file: name of
    the .vstpreset. None: we do not know the format, or this state has another form."""
    style, dash, name = os.path.splitext(file)[0].partition(" - ")
    if not dash:
        style, name = "", style
    if class_id == VITAL_CLASS_ID:
        if comp[:4] != b"VstW" or comp[16:20] != b"CcnK" or len(comp) < 177:
            return None
        (size,) = struct.unpack(">I", comp[172:176])
        text = comp[176:176 + size].split(b"\0", 1)[0]
        try:
            _, own = vital_parse(text)
        except ValueError:
            return None
        if own:  # may hold " - "
            whole = os.path.splitext(file)[0]
            if whole.startswith(safe(own) + " - "):
                style, name = safe(own), whole[len(safe(own)) + 3:]
        parts = ["Presets", style if own else "", name + ".vital"]
        return [p for p in parts if p], text
    if class_id == SURGE_XT_CLASS_ID:
        if comp[:4] != b"sub3" or not comp.endswith(JUCE_END_MARK):
            return None
        chunk = comp[:-len(JUCE_END_MARK)]
        head = (b"CcnK" + bytes(4) + b"FPCh" + struct.pack(">I", 1) + b"cjs3" + struct.pack(">II", 1, 1)
                + name.encode("utf-8")[:27].decode("utf-8", "ignore").encode("utf-8").ljust(28, b"\0")
                + struct.pack(">I", len(chunk)))
        return [p for p in (style, name + ".fxp") if p], head + chunk
    if class_id == SUPERMASSIVE_CLASS_ID:
        if comp[:4] != b"VC2!" or not comp.endswith(b"\0"):
            return None
        return ([p for p in (style, name + ".vpreset") if p],
                b'<?xml version="1.0" encoding="UTF-8"?>\n' + comp[8:-1] + b"\n")
    return None


def digest(p):
    """Same plugin + same state = same preset."""
    return hashlib.sha256(p.class_id.encode("ascii") + p.comp).hexdigest()
