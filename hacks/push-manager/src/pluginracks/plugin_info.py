#!/usr/bin/env python3
"""Plugin info for push-manager and make-vst3-preset.py. Stdlib only.

    plugin_info.py db <Live-plugins-1.db>  enabled plugins, JSON list
    plugin_info.py info <bundle.vst3>      vendor, classes, parameters, JSON
    plugin_info.py <bundle.vst3>           old list_params output (make-vst3-preset.py)

Runs on Push (Linux x86_64). Also runs on a Mac against the Mac build of a
plugin (same parameter IDs). make-vst3-preset.py sends it over ssh:

    ssh root@push.local python3 - /data/.vst3/Foo.vst3 < plugin_info.py

It loads the plugin, creates its edit controller, and reads each
ParameterInfo. It never opens audio, never shows a window, and does not
process any sound. It talks to the plugin through the VST3 COM tables by hand.
"""
import ctypes
import glob
import json
import os
import re
import signal
import sqlite3
import sys

c_void_pp = ctypes.POINTER(ctypes.c_void_p)


def tuid(a, b, c, d):
    """VST3 interface IDs on Linux: four big-endian 32-bit words."""
    return bytes(
        (w >> s) & 0xFF for w in (a, b, c, d) for s in (24, 16, 8, 0)
    )


IID_FUNKNOWN = tuid(0x00000000, 0x00000000, 0xC0000000, 0x00000046)
IID_ICOMPONENT = tuid(0xE831FF31, 0xF2D54301, 0x928EBBEE, 0x25697802)
IID_IEDITCONTROLLER = tuid(0xDCD7BBE3, 0x7742448D, 0xA874AACC, 0x979C759E)
IID_ICONNECTIONPOINT = tuid(0x70A4156F, 0x6E6E4026, 0x989148BF, 0xAA60D8D1)
IID_IPLUGINFACTORY2 = tuid(0x0007B650, 0xF24B4C0B, 0xA464EDB9, 0xF00B2ABB)
IID_IHOSTAPPLICATION = tuid(0x58E595CC, 0xDB2D4969, 0x8B6AAF8C, 0x36A664E5)

kCanAutomate, kIsReadOnly, kIsList, kIsHidden = 1, 2, 8, 16


class ParameterInfo(ctypes.Structure):
    _fields_ = [
        ("id", ctypes.c_uint32),
        ("title", ctypes.c_uint16 * 128),
        ("shortTitle", ctypes.c_uint16 * 128),
        ("units", ctypes.c_uint16 * 128),
        ("stepCount", ctypes.c_int32),
        ("defaultNormalizedValue", ctypes.c_double),
        ("unitId", ctypes.c_int32),
        ("flags", ctypes.c_int32),
    ]


class PClassInfo(ctypes.Structure):
    _fields_ = [
        ("cid", ctypes.c_uint8 * 16),  # not c_char: that stops at a zero byte
        ("cardinality", ctypes.c_int32),
        ("category", ctypes.c_char * 32),
        ("name", ctypes.c_char * 64),
    ]


class PClassInfo2(ctypes.Structure):
    _fields_ = [
        ("cid", ctypes.c_uint8 * 16),  # not c_char: that stops at a zero byte
        ("cardinality", ctypes.c_int32),
        ("category", ctypes.c_char * 32),
        ("name", ctypes.c_char * 64),
        ("classFlags", ctypes.c_uint32),
        ("subCategories", ctypes.c_char * 128),
        ("vendor", ctypes.c_char * 64),
        ("version", ctypes.c_char * 64),
        ("sdkVersion", ctypes.c_char * 64),
    ]


class PFactoryInfo(ctypes.Structure):
    _fields_ = [
        ("vendor", ctypes.c_char * 64),
        ("url", ctypes.c_char * 256),
        ("email", ctypes.c_char * 256),
        ("flags", ctypes.c_int32),
    ]


def u16(arr):
    chars = []
    for ch in arr:
        if ch == 0:
            break
        chars.append(chr(ch))
    return "".join(chars)


def method(obj, index, restype, *argtypes):
    """Call slot `index` of a COM object's vtable."""
    vtbl = ctypes.cast(
        ctypes.cast(obj, c_void_pp).contents, ctypes.POINTER(ctypes.c_void_p)
    )
    proto = ctypes.CFUNCTYPE(restype, ctypes.c_void_p, *argtypes)
    return lambda *a: proto(vtbl[index])(obj, *a)


# A minimal IHostApplication so plugins that insist on a host context start up.
_keep = []


def make_host():
    Q = ctypes.CFUNCTYPE(ctypes.c_int32, ctypes.c_void_p, ctypes.c_char_p, c_void_pp)
    R = ctypes.CFUNCTYPE(ctypes.c_uint32, ctypes.c_void_p)
    N = ctypes.CFUNCTYPE(ctypes.c_int32, ctypes.c_void_p, ctypes.POINTER(ctypes.c_uint16))
    C = ctypes.CFUNCTYPE(
        ctypes.c_int32, ctypes.c_void_p, ctypes.c_char_p, ctypes.c_char_p, c_void_pp
    )
    holder = ctypes.c_void_p()

    def query(_s, iid, out):
        raw = ctypes.string_at(iid, 16)
        if raw in (IID_FUNKNOWN, IID_IHOSTAPPLICATION):
            out[0] = ctypes.addressof(holder)
            return 0
        out[0] = None
        return -1  # kNoInterface

    def get_name(_s, buf):
        for i, ch in enumerate("push-hack\0"):
            buf[i] = ord(ch)
        return 0

    fns = [Q(query), R(lambda s: 1), R(lambda s: 1), N(get_name),
           C(lambda s, a, b, o: -1)]
    vtbl = (ctypes.c_void_p * len(fns))(*[ctypes.cast(f, ctypes.c_void_p) for f in fns])
    holder.value = ctypes.addressof(vtbl)
    _keep.extend([fns, vtbl, holder])
    return ctypes.addressof(holder)


def find_module(path):
    if path.endswith(".so"):
        return path
    if sys.platform == "darwin":
        hits = [h for h in glob.glob(os.path.join(path, "Contents", "MacOS", "*"))
                if os.path.isfile(h)]
    else:
        hits = glob.glob(os.path.join(path, "Contents", "x86_64-linux", "*.so"))
    if not hits:
        sys.exit("no plugin binary inside " + path)
    return hits[0]


def open_factory(path):
    lib = ctypes.CDLL(find_module(path))
    lib.GetPluginFactory.restype = ctypes.c_void_p
    entry = "bundleEntry" if sys.platform == "darwin" else "ModuleEntry"
    if hasattr(lib, entry):
        getattr(lib, entry).argtypes = [ctypes.c_void_p]
        getattr(lib, entry)(None)
    return lib.GetPluginFactory()


def audio_classes(factory):
    """PClassInfo of every Audio Module Class."""
    count = method(factory, 4, ctypes.c_int32)()
    out = []
    for i in range(count):
        info = PClassInfo()
        method(factory, 5, ctypes.c_int32, ctypes.c_int32, ctypes.POINTER(PClassInfo))(
            i, ctypes.byref(info)
        )
        if info.category == b"Audio Module Class":
            out.append((i, info))
    return out


class ParamError(Exception):
    pass


def read_class_params(factory, host, info):
    """ParameterInfo list of one class: create it, find its controller, read."""
    comp = ctypes.c_void_p()
    res = method(factory, 6, ctypes.c_int32, ctypes.c_char_p, ctypes.c_char_p, c_void_pp)(
        bytes(info.cid), IID_ICOMPONENT, ctypes.byref(comp)
    )
    if res != 0 or not comp.value:
        raise ParamError("createInstance(IComponent) failed: %d" % res)
    method(comp, 3, ctypes.c_int32, ctypes.c_void_p)(host)  # initialize

    # Prefer a separate controller (JUCE plugins fill their parameter list
    # only once the component and controller are connected). A single-
    # component plugin answers queryInterface on the component instead.
    ctrl = ctypes.c_void_p()
    split = False
    cid = ctypes.create_string_buffer(16)
    if method(comp, 5, ctypes.c_int32, ctypes.c_char_p)(cid) == 0 and any(cid.raw):
        res = method(factory, 6, ctypes.c_int32, ctypes.c_char_p, ctypes.c_char_p, c_void_pp)(
            cid.raw, IID_IEDITCONTROLLER, ctypes.byref(ctrl)
        )
        split = res == 0 and bool(ctrl.value)
    if split:
        method(ctrl, 3, ctypes.c_int32, ctypes.c_void_p)(host)
        cp_c, cp_e = ctypes.c_void_p(), ctypes.c_void_p()
        if (method(comp, 0, ctypes.c_int32, ctypes.c_char_p, c_void_pp)(
                IID_ICONNECTIONPOINT, ctypes.byref(cp_c)) == 0
                and method(ctrl, 0, ctypes.c_int32, ctypes.c_char_p, c_void_pp)(
                IID_ICONNECTIONPOINT, ctypes.byref(cp_e)) == 0):
            method(cp_c, 3, ctypes.c_int32, ctypes.c_void_p)(cp_e)
            method(cp_e, 3, ctypes.c_int32, ctypes.c_void_p)(cp_c)
    else:
        ctrl = ctypes.c_void_p()
        res = method(comp, 0, ctypes.c_int32, ctypes.c_char_p, c_void_pp)(
            IID_IEDITCONTROLLER, ctypes.byref(ctrl)
        )
        if res != 0 or not ctrl.value:
            raise ParamError("plugin has no edit controller")

    n = method(ctrl, 8, ctypes.c_int32)()
    params = []
    for i in range(n):
        p = ParameterInfo()
        if method(ctrl, 9, ctypes.c_int32, ctypes.c_int32, ctypes.POINTER(ParameterInfo))(
            i, ctypes.byref(p)
        ) == 0:
            params.append(p)
    # Skip terminate(): some plugins block on UI/audio threads we never started.
    return params


def list_params(path):
    factory = open_factory(path)
    host = make_host()
    classes = audio_classes(factory)
    if not classes:
        sys.exit("plugin has no Audio Module Class")
    results = []
    for _, info in classes:
        try:
            raw = read_class_params(factory, host, info)
        except ParamError as e:
            sys.exit(str(e))
        params = [{
            "id": p.id,
            "title": u16(p.title),
            "units": u16(p.units),
            "steps": p.stepCount,
            "list": bool(p.flags & kIsList),
            "hidden": bool(p.flags & (kIsHidden | kIsReadOnly)),
            "automatable": bool(p.flags & kCanAutomate),
        } for p in raw]
        results.append({"class": info.name.decode("utf-8", "replace"), "params": params})
    return results


def kind_of(sub):
    parts = sub.split("|")
    if "Instrument" in parts:
        return "instrument"
    if "Fx" in parts:
        return "effect"
    return "other"


def plugin_info(path):
    factory = open_factory(path)
    host = make_host()
    fi = PFactoryInfo()
    method(factory, 3, ctypes.c_int32, ctypes.POINTER(PFactoryInfo))(ctypes.byref(fi))
    # IPluginFactory2 is optional: without it every kind is "other"
    f2 = ctypes.c_void_p()
    if method(factory, 0, ctypes.c_int32, ctypes.c_char_p, c_void_pp)(
            IID_IPLUGINFACTORY2, ctypes.byref(f2)) != 0:
        f2 = None
    classes = []
    for idx, info in audio_classes(factory):
        kind = "other"
        if f2:
            i2 = PClassInfo2()
            if method(f2, 7, ctypes.c_int32, ctypes.c_int32, ctypes.POINTER(PClassInfo2))(
                    idx, ctypes.byref(i2)) == 0:
                kind = kind_of(i2.subCategories.decode("utf-8", "replace"))
        name = info.name.decode("utf-8", "replace")
        raw = []
        if kind != "other":
            try:
                raw = read_class_params(factory, host, info)
            except ParamError as e:
                print("%s: %s" % (name, e), file=sys.stderr)
        classes.append({
            "uid": bytes(info.cid).hex().upper(),
            "name": name,
            "kind": kind,
            "params": [{
                "id": p.id,
                "title": u16(p.title),
                "flags": p.flags,
                "list": bool(p.flags & kIsList),
            } for p in raw],
        })
    return {"vendor": fi.vendor.decode("utf-8", "replace"), "classes": classes}


def db_plugins(path):
    """Enabled plugins of Live's plugin database. Read-only, never waits long."""
    con = sqlite3.connect("file:%s?mode=ro" % path, uri=True, timeout=2)
    con.text_factory = lambda b: b.decode("utf-8", "replace")
    try:
        rows = con.execute(
            "select p.dev_identifier, coalesce(p.name, ''), coalesce(p.vendor, ''), m.path from plugins p "
            "join plugin_modules m on m.module_id = p.module_id where p.enabled = 1"
        ).fetchall()
    finally:
        con.close()
    out = []
    for ident, name, vendor, mod in rows:
        # device:vst3:<type>:<uuid>?n=Name ; every type, kind comes from info
        m = re.match(r"device:vst3:(\w+):([0-9a-fA-F-]{32,36})", ident or "")
        h = m.group(2).replace("-", "") if m else ""
        if len(h) != 32:
            continue
        out.append({"uid": h.upper(), "name": name, "vendor": vendor, "path": mod, "type": m.group(1)})
    return out


def guarded(fn):
    """Run fn with fd 1 on stderr (plugins print), write its JSON to the real stdout."""
    saved = os.dup(1)
    os.dup2(2, 1)
    try:
        res = fn()
        sys.stdout.flush()
    finally:
        os.dup2(saved, 1)
    data = json.dumps(res).encode()
    while data:
        data = data[os.write(saved, data):]


def set_limit():
    """Push-manager can die first and never stop us. A plugin may hang in C, so
    no Python handler: the default action ends the process."""
    limit = int(os.environ.get("PUSH_HACK_LIMIT") or 0)
    if limit > 0:
        signal.signal(signal.SIGALRM, signal.SIG_DFL)
        signal.alarm(limit)


def main(argv):
    set_limit()
    if len(argv) == 3 and argv[1] == "db":
        def fn():
            try:
                return db_plugins(argv[2])
            except sqlite3.Error as e:
                sys.exit("db: %s" % e)
    elif len(argv) == 3 and argv[1] == "info":
        fn = lambda: plugin_info(argv[2])
    elif len(argv) == 2:
        fn = lambda: list_params(argv[1])
    else:
        sys.exit("usage: plugin_info.py db <plugins.db> | info <plugin.vst3> | <plugin.vst3>")
    guarded(fn)
    os._exit(0)  # do not run plugin static destructors


if __name__ == "__main__":
    main(sys.argv)
