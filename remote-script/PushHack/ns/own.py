# own: the track, device, clip and part of the clip grid that a second surface looks at. The Push's own selection
# stays as it is. One for the whole script, as for play.
#
# Each topic is built only while somebody listens. What is gone or was never there is null, once. "selected" and
# "playing" are looked up each time, so they follow Live.

from ..errors import CommandError
from ..registry import NULL
from . import device as devices
from . import notes as sounds
from . import track as tracks
from .banks import Banks
from .common import (MAX_DEPTH, bad, chains_of, clip_of, color_int, device_of, devices_in, index_of, known,
                     mixer_params, parent_of, safe, to_float, to_int, track_of)
from .hold import hold

MAX_SIDE = 64
MAX_NOTES = 2000
MAX_VOLUMES = 32          # chains. 128 volumes cost 2 ms
GONE = "id:0"
INSTRUMENT = 1             # Device.type

# a key of own.set -> the topics that show it
SHOWN_IN = {"track": ("own.track", "own.drums", "own.slices"), "device_id": ("own.device",), "clip_id": ("own.clip", "own.play", "own.notes"),
            "window": ("own.window",), "notes": ("own.notes",)}


# ---- what the topics say ----
def _on(dev):
    ps = safe(lambda: dev.parameters)
    return bool(safe(lambda: ps[0].value, 1.0))


def _short(dev):
    return {"id": known("device", dev), "name": safe(lambda: dev.name, ""), "on": _on(dev),
            "type": safe(lambda: int(dev.type), 0), "chains": len(safe(lambda: dev.chains, []))}


def _is_drums(dev):
    return bool(safe(lambda: dev.can_have_drum_pads, False))


def _auto(p):
    return safe(lambda: int(p.automation_state), 0)


def _param(i, p):
    return dict(devices.param(i, p), id=known("param", p))


def _window_track(t, i):
    return {"id": known("track", t), "ref": i, "name": safe(lambda: t.name, ""), "color": color_int(t),
            "kind": "group" if safe(lambda: t.is_foldable, False)
                    else "midi" if safe(lambda: t.has_midi_input, False) else "audio",
            "playing": safe(lambda: int(t.playing_slot_index), -1), "fired": safe(lambda: int(t.fired_slot_index), -1),
            "arm": hold.is_armed(t), "mute": bool(safe(lambda: t.mute, False)),
            "solo": bool(safe(lambda: t.solo, False))}


def _cell(slot):
    if not slot.has_clip:
        return None if safe(lambda: slot.has_stop_button, True) else False
    c = slot.clip
    return {"id": known("clip", c), "name": c.name or "", "color": color_int(c), "playing": bool(c.is_playing),
            "triggered": bool(slot.is_triggered), "recording": bool(c.is_recording), "midi": bool(c.is_midi_clip)}


def window(song, w):
    all_t, all_s = list(song.tracks), list(song.scenes)
    ts = all_t[w["track"]:w["track"] + w["tracks"]]
    ss = all_s[w["scene"]:w["scene"] + w["scenes"]]
    slots = [list(t.clip_slots)[w["scene"]:w["scene"] + len(ss)] for t in ts]
    return {"track": w["track"], "scene": w["scene"], "total_tracks": len(all_t), "total_scenes": len(all_s),
            "tracks": [_window_track(t, w["track"] + i) for i, t in enumerate(ts)],
            "scenes": [{"id": safe(lambda: int(s._live_ptr)), "name": safe(lambda: s.name, ""), "color": color_int(s),
                        "triggered": bool(safe(lambda: s.is_triggered, False))} for s in ss],
            "grid": [[_cell(col[i]) if i < len(col) else None for col in slots] for i in range(len(ss))]}


def _on_track(dev):
    out = dict(_short(dev), **{"class": safe(lambda: dev.class_name, ""), "drums": _is_drums(dev)})
    if out["chains"] and not out["drums"]:
        out["instrument"] = next((d.class_name for c in chains_of(dev) for d in devices_in(c)
                                  if int(d.type) == INSTRUMENT and not (d.can_have_chains and not _is_drums(d))), None)
    return out


def track(song, t):
    out = tracks.get(song, {"track": "id:%d" % known("track", t)})
    del out["meters"]          # another one in each tick. The topic "meters" has them
    for d, p in zip([out["volume"], out["pan"]] + out["sends"], mixer_params(t)):
        d.update(id=known("param", p), auto=_auto(p))
    out["devices"] = [_on_track(d) for d in t.devices]
    kit = _drum_rack(t)
    out["drum_rack"] = known("device", kit) if kit is not None else None
    clip = _playing_clip(t)
    out["clip_id"] = known("clip", clip) if clip is not None else None
    return out


def _way_to(dev):
    """[rack, chain, rack, chain] around the device, and the track."""
    way, x = [], parent_of(dev)
    for _ in range(MAX_DEPTH):
        rack = parent_of(x) if x is not None and not hasattr(x, "clip_slots") and hasattr(x, "devices") else None
        if rack is None or not hasattr(rack, "parameters"):
            break
        way = [rack, x] + way
        x = parent_of(rack)
    return way, x


def _volume(chain):
    p = safe(lambda: chain.mixer_device.volume)
    return None if p is None else dict(tracks._param(p), id=known("param", p))


def _chain(c, with_volume):
    out = {"id": known("chain", c), "name": safe(lambda: c.name, ""), "color": color_int(c),
           "mute": bool(safe(lambda: c.mute, False)), "solo": bool(safe(lambda: c.solo, False)),
           "devices": [dict(_short(d), drums=_is_drums(d)) for d in safe(lambda: list(c.devices), [])]}
    if with_volume:
        out["volume"] = _volume(c)
    return out


def device(song, dev, banks):
    way, t = _way_to(dev)
    chains = chains_of(dev)
    holder = way[-1] if way else t
    beside = safe(lambda: list(holder.devices), [])
    ids = [known("chain" if i % 2 else "device", x) for i, x in enumerate(way)]
    params = [_param(i, p) for i, p in enumerate(dev.parameters)]
    pages = banks.of(dev, params)
    return dict(_short(dev), **{
        "class": safe(lambda: dev.class_name, ""), "track": tracks.ref_of(song, t), "index": index_of(beside, dev),
        "path": [{"id": n, "name": safe(lambda: x.name, "")} for n, x in zip(ids, way)],
        "params": params,
        "chains": [_chain(c, len(chains) <= MAX_VOLUMES) for c in chains],
        "drums": _is_drums(dev), "macros": safe(lambda: int(dev.visible_macro_count), 0),
        "parent": {"device_id": ids[-2], "chain_id": ids[-1]} if way else None,
        "siblings": [_short(d) for d in beside]}, **({"banks": pages} if pages else {}))


def drums(rack):
    pads = []
    for p in rack.drum_pads:
        cs = p.chains
        if len(cs):
            pads.append({"note": int(p.note), "name": p.name, "mute": bool(p.mute), "solo": bool(p.solo),
                         "color": color_int(cs[0]), "chain_id": known("chain", cs[0])})
    return {"device_id": known("device", rack), "selected": safe(lambda: int(rack.view.selected_drum_pad.note)), "pads": pads}


def slices(simpler):
    return dict(sounds.slices_of(simpler), device_id=known("device", simpler))


def clip(song, c):
    slot = parent_of(c)
    t = parent_of(slot)
    midi = bool(c.is_midi_clip)
    out = {"id": known("clip", c), "track": tracks.ref_of(song, t),
           "scene": index_of(safe(lambda: list(t.clip_slots), []), slot),
           "name": c.name or "", "color": color_int(c), "midi": midi, "length": float(c.length),
           "looping": bool(c.looping), "loop_start": float(c.loop_start), "loop_end": float(c.loop_end),
           "start": float(c.start_marker), "end": float(c.end_marker),
           "signature": [int(c.signature_numerator), int(c.signature_denominator)],
           "launch_mode": int(c.launch_mode), "launch_quantization": int(c.launch_quantization),
           "legato": bool(c.legato), "muted": bool(c.muted), "playing": bool(c.is_playing),
           "triggered": bool(c.is_triggered), "recording": bool(c.is_recording),
           "overdub": bool(safe(lambda: c.is_overdubbing, False)), "automation": bool(safe(lambda: c.has_envelopes, False))}
    if not midi:
        out.update(warping=bool(c.warping), warp_mode=int(c.warp_mode), gain=float(c.gain),
                   gain_text=str(c.gain_display_string), pitch=int(c.pitch_coarse), fine=int(c.pitch_fine))
    return out


def notes(c, part):
    lo, hi = part["from"], part["to"]
    ns = list(c.get_notes_extended(0, 128, lo, hi - lo))
    out = {"clip_id": known("clip", c), "from": lo, "to": hi,
           "notes": [[int(n.note_id), int(n.pitch), round(float(n.start_time), 5), round(float(n.duration), 5),
                      round(float(n.velocity), 2), bool(n.mute), round(float(n.probability), 3)] for n in ns[:MAX_NOTES]]}
    if len(ns) > MAX_NOTES:
        out["more"] = True
    return out


# ---- what is picked ----
def _drum_rack(t):
    return next((d for d in devices_in(t) if _is_drums(d)), None)


def _sliced(t):
    return next((d for d in t.devices if hasattr(d, "sample") and safe(lambda: int(d.playback_mode)) == sounds.SLICING), None)


def _playing_clip(t):
    i = safe(lambda: int(t.playing_slot_index), -1)
    slot = safe(lambda: t.clip_slots[i]) if i >= 0 else None
    return slot.clip if slot is not None and slot.has_clip else None


def _whole(value, low):
    n = to_int(value)
    if n < low:
        raise bad("bad_arg")
    return n


def _a_track(song, ref):
    if ref is None or ref == "selected":
        return ref
    if not isinstance(ref, (int, str)) or isinstance(ref, bool):
        raise bad("bad_arg")
    if isinstance(ref, str) and ref != "master" and not ref.startswith(("id:", "return:")):
        to_int(ref)
    try:
        return "id:%d" % (known("track", track_of(song, ref)) or 0)     # by number: it stays when tracks move
    except CommandError:
        return GONE


def _an_id(word):
    return lambda song, v: v if v is None or v == word else to_int(v)


def _a_window(song, w):
    if w is None:
        return None
    if not isinstance(w, dict):
        raise bad("bad_arg")
    w = {"track": _whole(w.get("track", 0), 0), "scene": _whole(w.get("scene", 0), 0),
         "tracks": _whole(w.get("tracks", 8), 1), "scenes": _whole(w.get("scenes", 8), 1)}
    if max(w["tracks"], w["scenes"]) > MAX_SIDE:
        raise bad("too_big")
    return w


def _a_part(song, p):
    if p is None:
        return None
    if not isinstance(p, dict):
        raise bad("bad_arg")
    p = {"from": to_float(p.get("from")), "to": to_float(p.get("to"))}
    if p["to"] <= p["from"]:
        raise bad("bad_arg")
    return p


KEYS = {"track": _a_track, "device_id": _an_id("selected"), "clip_id": _an_id("playing"), "window": _a_window,
        "notes": _a_part}


class Own(object):
    def __init__(self, send_again):
        self._send_again = send_again
        self.forget()

    def forget(self):
        self._banks = Banks()
        self._is = dict.fromkeys(KEYS)

    def set(self, song, msg):
        new = {k: check(song, msg[k]) for k, check in KEYS.items() if k in msg}
        if not new:
            raise bad("no_changes")
        self._is.update(new)
        shown = {t for k in new for t in SHOWN_IN[k]}
        if "track" in new:
            shown |= {t for k, word in (("device_id", "selected"), ("clip_id", "playing")) if self._is[k] == word
                      for t in SHOWN_IN[k]}
        self._send_again(shown)
        return dict(self._is)

    def _track(self, song):
        ref = self._is["track"]
        return None if ref is None else track_of(song, ref)

    def _device(self, song):
        n = self._is["device_id"]
        if n == "selected":
            t = self._track(song)
            return None if t is None else t.view.selected_device
        return None if n is None else device_of(song, {"device_id": n})

    def _clip(self, song):
        n = self._is["clip_id"]
        if n == "playing":
            t = self._track(song)
            return None if t is None else _playing_clip(t)
        return None if n is None else clip_of(song, {"clip_id": n})

    # ---- topics ----
    def window(self, song):
        w = self._is["window"]
        return NULL if w is None else window(song, w)

    def track(self, song):
        return _or_null(self._track, song, lambda t: track(song, t))

    def device(self, song):
        return _or_null(self._device, song, lambda d: device(song, d, self._banks))

    def clip(self, song):
        return _or_null(self._clip, song, lambda c: clip(song, c))

    def notes(self, song):
        part = self._is["notes"]
        if part is None:
            return NULL
        return _or_null(self._clip, song, lambda c: notes(c, part) if c.is_midi_clip else NULL)

    def drums(self, song):
        return self._part_of_track(song, _drum_rack, drums)

    def slices(self, song):
        return self._part_of_track(song, _sliced, slices)

    def _part_of_track(self, song, find, build):
        t = _found(self._track, song)
        x = find(t) if t is not None else None
        return NULL if x is None else build(x)

    def play(self, song):
        c = _found(self._clip, song)
        return {"playing": bool(song.is_playing), "beat": round(float(song.current_song_time), 3),
                "tempo": round(float(song.tempo), 4),
                "pos": round(float(c.playing_position), 4) if c is not None and c.is_playing else None}


def _found(pick, song):
    try:
        return pick(song)
    except CommandError:
        return None


def _or_null(pick, song, build):
    x = _found(pick, song)
    return NULL if x is None else build(x)


def register(reg):
    own = Own(reg.send_again)
    reg.command("own", "set", own.set)
    reg.on_new_set(own.forget)
    reg.topic("own.window", own.window, every=2)
    reg.topic("own.track", own.track, every=2)
    reg.topic("own.device", own.device, every=2)
    reg.topic("own.clip", own.clip, every=2)
    reg.topic("own.play", own.play, every=1)
    reg.topic("own.notes", own.notes, every=3)
    reg.topic("own.drums", own.drums, every=5)
    reg.topic("own.slices", own.slices, every=5)
