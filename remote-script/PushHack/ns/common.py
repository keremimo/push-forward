# Shared helpers for the namespaces: resolve tracks, scenes, clips and devices
# from the references a client sends, and read numbers safely. No Live imports.
#
# References:
#   track   an index into song.tracks, "master", "return:N" (return track N),
#           "selected", or "id:N" (Live's own number, stays when tracks move)
#   scene   an index into song.scenes, or "id:N"
#   clip    "track" and "scene", or "clip_id"
#   device  a "device" index on the track, or a "path" list: [device, chain,
#           device, ...] to walk into racks, or "device_id": Live's own number
#   chain   "chain_id"
#   param   "param_id": of a device, or of the mixer of a track

import math

from ..errors import CommandError


def bad(code):
    return CommandError(code)


def to_int(value, code="bad_arg"):
    try:
        if isinstance(value, bool):
            raise ValueError
        return int(value)
    except (TypeError, ValueError, OverflowError):
        raise bad(code)


def to_float(value, code="bad_arg"):
    try:
        if isinstance(value, bool):
            raise ValueError
        v = float(value)
    except (TypeError, ValueError, OverflowError):
        raise bad(code)
    if not math.isfinite(v):
        raise bad(code)
    return v


def clamp(v, lo, hi):
    return max(lo, min(hi, v))


MAX_DEPTH = 16     # racks in racks


def id_of(obj):
    """Live's own number of a track, device, ...: stays when it moves or gets a
    new name, until Live ends or another Set opens. None: this Live has none.
    Each access gives another wrapper object, so `is` says nothing."""
    n = safe(lambda: int(obj._live_ptr))
    return n or None


# Objects of Live by their number, so that a search is rare: one through all devices of a big Set takes long. Live
# gives a deleted object the number 0, so an old one is never taken for another.
_known = {"track": {}, "device": {}, "chain": {}, "param": {}, "clip": {}}
MAX_KNOWN = 20000      # of one kind
# Numbers that were searched and not found: a client that did not see that a device is gone asks for it again and
# again, and so do we for the topics of own. A track is found at once.
_missed = {"device": set(), "chain": set(), "param": set(), "clip": set()}


def forget():
    """Another Set is open."""
    for of_a_kind in list(_known.values()) + list(_missed.values()):
        of_a_kind.clear()


def known(kind, obj):
    """The number of obj, and remembers it for a client that names it next."""
    n = id_of(obj)
    if n is not None:
        if len(_known[kind]) >= MAX_KNOWN:
            _known[kind].clear()
        _known[kind][n] = obj
    return n


def _named(kind, value, code, objects):
    """The object of this kind with the number `value`: one we know, else the first of objects()."""
    n = to_int(value, code)
    obj = _known[kind].get(n)
    if obj is not None:
        if id_of(obj) == n:
            return obj
        del _known[kind][n]
    missed = _missed.get(kind, set())
    if n not in missed:
        for obj in objects():
            if id_of(obj) == n:
                known(kind, obj)
                return obj
        if len(missed) >= MAX_KNOWN:
            missed.clear()
        missed.add(n)
    raise bad(code)


def _number_in(ref):
    """The N of "id:N", else None."""
    return ref[len("id:"):] if isinstance(ref, str) and ref.startswith("id:") else None


def devices_in(holder, depth=0):
    """All devices of a track or a chain, those in racks too."""
    for d in safe(lambda: list(holder.devices), []):
        yield d
        if depth < MAX_DEPTH and safe(lambda: d.can_have_chains, True):
            for chain in chains_of(d):
                for x in devices_in(chain, depth + 1):
                    yield x


def chains_of(dev):
    return safe(lambda: list(dev.chains), []) + safe(lambda: list(dev.return_chains), [])


def all_devices(song):
    for t in all_tracks(song):
        for d in devices_in(t):
            yield d


def _all_chains(song):
    for d in all_devices(song):
        for c in chains_of(d):
            yield c


def _all_clips(song):
    for t in song.tracks:
        for s in safe(lambda: list(t.clip_slots), []):
            if safe(lambda: s.has_clip, False):
                yield s.clip


def mixer_params(track):
    m = safe(lambda: track.mixer_device)
    return [] if m is None else [m.volume, m.panning] + safe(lambda: list(m.sends), [])


def _all_params(song):
    for t in all_tracks(song):
        for p in mixer_params(t):
            yield p
    for d in all_devices(song):
        for p in safe(lambda: list(d.parameters), []):
            yield p


def chain_of(song, msg):
    return _named("chain", msg["chain_id"], "bad_chain", lambda: _all_chains(song))


def param_of(song, msg):
    return _named("param", msg["param_id"], "bad_param", lambda: _all_params(song))


def parent_of(obj):
    return safe(lambda: obj.canonical_parent)


def all_tracks(song):
    return list(song.tracks) + list(song.return_tracks) + [song.master_track]


def track_around(song, obj):
    """The track that a device or a chain is on."""
    x, tracks = parent_of(obj), all_tracks(song)
    while x is not None and not any(t == x for t in tracks):
        x = parent_of(x)
    return x


def track_of(song, ref):
    """The Track a client names. Raises bad_track."""
    if ref == "master":
        return song.master_track
    if ref == "selected":
        return song.view.selected_track
    if isinstance(ref, str) and ref.startswith("return:"):
        i = to_int(ref[len("return:"):], "bad_track")
        rts = list(song.return_tracks)
        if not 0 <= i < len(rts):
            raise bad("bad_track")
        return rts[i]
    if _number_in(ref) is not None:
        return _named("track", _number_in(ref), "bad_track", lambda: all_tracks(song))
    i = to_int(ref, "bad_track")
    tracks = list(song.tracks)
    if not 0 <= i < len(tracks):
        raise bad("bad_track")
    return tracks[i]


def scene_index(song, ref):
    """The place of the scene a client names. Raises bad_scene."""
    scenes = list(song.scenes)
    n = _number_in(ref)
    if n is None:
        i = to_int(ref, "bad_scene")
    else:
        n = to_int(n, "bad_scene")
        i = next((i for i, s in enumerate(scenes) if id_of(s) == n), -1)
    if not 0 <= i < len(scenes):
        raise bad("bad_scene")
    return i


def scene_of(song, ref):
    return list(song.scenes)[scene_index(song, ref)]


def _clip_by_id(song, msg):
    return _named("clip", msg["clip_id"], "no_clip", lambda: _all_clips(song))


def slot_of(song, msg):
    """The ClipSlot at msg["track"] x msg["scene"], or that of msg["clip_id"]."""
    if "clip_id" in msg:
        slot = parent_of(_clip_by_id(song, msg))
        if not hasattr(slot, "has_clip"):
            raise bad("no_clip")        # a clip of the arrangement
        return slot
    track = track_of(song, msg.get("track"))
    slots = getattr(track, "clip_slots", None)
    if slots is None:
        raise bad("bad_track")  # master and return tracks have no slots
    ref = msg.get("scene")
    i = to_int(ref, "bad_scene") if _number_in(ref) is None else scene_index(song, ref)
    slots = list(slots)
    if not 0 <= i < len(slots):
        raise bad("bad_scene")
    return slots[i]


def clip_of(song, msg):
    """The Clip at track x scene, the one with the number msg["clip_id"], or the
    detail clip when msg has "detail"."""
    if "clip_id" in msg:
        return _clip_by_id(song, msg)
    if msg.get("detail"):
        clip = song.view.detail_clip
    else:
        slot = slot_of(song, msg)
        clip = slot.clip if slot.has_clip else None
    if clip is None:
        raise bad("no_clip")
    return clip


def device_of(song, msg):
    """The Device at msg["track"] and msg["device"] (or msg["path"]), or the one
    with the number msg["device_id"], wherever it is."""
    if "device_id" in msg:
        return _named("device", msg["device_id"], "bad_device", lambda: all_devices(song))
    track = track_of(song, msg.get("track"))
    path = msg.get("path")
    if path is None:
        path = [msg.get("device")]
    if not isinstance(path, list) or not path:
        raise bad("bad_device")
    devices = list(track.devices)
    dev = None
    for step, idx in enumerate(path):
        i = to_int(idx, "bad_device")
        if step % 2 == 0:  # a device in the current list
            if not 0 <= i < len(devices):
                raise bad("bad_device")
            dev = devices[i]
            devices = None
        else:              # a chain of the device found so far
            chains = list(getattr(dev, "chains", []))
            if not 0 <= i < len(chains):
                raise bad("bad_device")
            devices = list(chains[i].devices)
    if devices is not None and dev is not None and len(path) % 2 == 0:
        raise bad("bad_device")  # a path must end on a device
    if dev is None:
        raise bad("bad_device")
    return dev


def not_recording(clip):
    """Until a new recording is done its loop is 63072000 beats long. In an overdub it has its length."""
    if safe(lambda: clip.is_recording, False) and not safe(lambda: clip.is_overdubbing, False):
        raise bad("recording")
    return clip


def index_of(seq, item):
    for i, x in enumerate(seq):
        if x == item:
            return i
    return -1


def color_int(obj):
    try:
        return int(obj.color)
    except Exception:
        return 0


def safe(fn, default=None):
    try:
        return fn()
    except Exception:
        return default


def register(reg):
    forget()          # Live can start the script again for another Set, and keeps the modules
    reg.on_new_set(forget)
