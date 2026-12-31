# load: something of Live's browser at a place we name. What is selected on the Push comes back.
#
# Live loads only by what is selected, and does not always do what we want: an instrument for an audio track comes on a
# new track, one for a track with a synth takes the place of that synth, a preset of the synth goes into it, whatever
# effect is selected. So we look where it landed, and delete nothing if it is not where it was meant to be.
#
# Never the hot-swap of Live (Browser.hotswap_target): it filters the browser, and all folders are empty then.
# So "replace" loads behind the old device and deletes that.

from .browser import is_set
from .common import (all_devices, bad, device_of, devices_in, id_of, index_of, known, parent_of, safe, scene_index,
                     to_int, track_around, track_of)
from .keep import Held
from .track import ref_of

INSTRUMENT = 1                    # Device.type
BY_ENDING = {"adg": "preset", "adv": "preset", "vstpreset": "preset", "aupreset": "preset", "alc": "clip",
             "wav": "sample", "aif": "sample", "aiff": "sample", "flac": "sample", "mp3": "sample", "ogg": "sample",
             "m4a": "sample", "mid": "midi_file", "agr": "groove", "als": "set"}
BY_ADDRESS = (("query:Synths", "instrument"), ("query:Drums", "instrument"), ("query:AudioFx", "audio_effect"),
              ("query:MidiFx", "midi_effect"), ("query:M4L#Max%20Instrument", "instrument"),
              ("query:M4L#Max%20Audio", "audio_effect"), ("query:M4L#Max%20MIDI", "midi_effect"))


def kind_of(item):
    """None: a folder, or Live does not say."""
    if not item.is_loadable:
        return None
    uri = item.uri
    if uri.startswith("query:Plugins"):
        return "plugin"
    if item.is_device:
        return next((kind for start, kind in BY_ADDRESS if uri.startswith(start)), None)
    return BY_ENDING.get(item.name.rpartition(".")[2].lower())


class Place(object):
    """Where on the track, checked before anything changes."""

    def __init__(self, song, t, msg):
        where = [k for k in ("replace", "after", "before") if msg.get(k) is not None]
        if len(where) > 1:
            raise bad("bad_arg")
        self.track, self.how = t, where[0] if where else None
        self.beside = self.holder = self.rack = self.pad = None
        if where:
            self.beside = _on_track(song, t, msg[where[0]])
            self.holder = parent_of(self.beside)
            self.was = [id_of(d) for d in self.holder.devices]
            self.at = self.was.index(id_of(self.beside))
        if msg.get("pad") is not None:
            self._find_pad(song, msg)

    def _find_pad(self, song, msg):
        if msg.get("device_id") is not None:
            self.rack = _on_track(song, self.track, msg["device_id"])
        else:
            self.rack = next((d for d in devices_in(self.track) if _is_drums(d)), None)
        if self.rack is None or not _is_drums(self.rack):
            raise bad("not_a_drum_rack")
        note = to_int(msg["pad"], "bad_pad")
        self.pad = next((p for p in self.rack.drum_pads if p.note == note), None)
        if self.pad is None:
            raise bad("bad_pad")

    def select(self, song, mode):
        song.view.selected_track = self.track
        if self.rack is not None:
            song.view.select_device(self.rack)
            self.rack.view.selected_drum_pad = self.pad
        if self.beside is not None:
            song.view.select_device(self.beside)
            self.track.view.device_insert_mode = mode.selected_left if self.how == "before" else mode.selected_right

    def has(self, song, dev):
        up = parent_of(dev)
        if self.pad is not None:
            return self._on_pad(up)
        return up == self.holder if self.holder is not None else track_around(song, dev) == self.track

    def _on_pad(self, chain):
        """If the pad has a rack, Live puts a sound into that one. So we go up to the chain of our rack.
        The pad can have its old chains for a moment. So: a chain that is on no other pad."""
        while chain is not None and parent_of(chain) != self.rack:
            chain = parent_of(chain)
        n = id_of(chain)
        return chain is not None \
            and not any(id_of(c) == n for p in self.rack.drum_pads if p.note != self.pad.note for c in p.chains)

    def on_it(self):
        """The first device on the pad."""
        return next((d for c in self.pad.chains for d in c.devices), None)

    def took(self, song, dev, is_new):
        """dev stands where it was meant to be, and all others stand where they were."""
        if not self.has(song, dev):
            return False
        if self.beside is None:
            return True
        if not is_new:
            return self.how == "replace" and dev == self.beside
        now, i = [id_of(d) for d in self.holder.devices], self.at + (self.how != "before")
        return now == self.was[:i] + [id_of(dev)] + self.was[i:] \
            or self.how == "replace" and now == self.was[:self.at] + [id_of(dev)] + self.was[i:]


def _is_drums(dev):
    return bool(safe(lambda: dev.can_have_drum_pads, False))


def _on_track(song, t, number):
    dev = device_of(song, {"device_id": number})
    if not any(d == dev for d in devices_in(t)):
        raise bad("bad_device")
    return dev


def _new_one(song, names, place, kind):
    """(the device that was loaded, it was not there before). None: a clip, or a plugin that comes later."""
    dev = next((d for d in all_devices(song) if id_of(d) not in names), None)
    if dev is not None:
        return dev, True
    # a preset of the synth that is there: Live loads it into that one
    dev = next((d for d in devices_in(place.track) if names.get(id_of(d)) != d.name), None)
    if dev is not None or kind not in ("preset", "instrument", "sample"):
        return dev, False
    # the same once more
    if place.pad is not None:
        dev = place.on_it()
    else:
        dev = place.beside if place.beside is not None and _is_instrument(place.beside) \
            else next((d for d in place.track.devices if _is_instrument(d)), None)
    return dev, False


def _is_instrument(dev):
    return safe(lambda: int(dev.type)) == INSTRUMENT


def _slot_for(song, t, msg):
    """Live puts a sample in the scene that is selected, over the clip there. So: the scene that was asked for, or the
    next one that is empty here."""
    slots = list(t.clip_slots)
    if msg.get("scene") is not None:
        i = scene_index(song, msg["scene"])
    else:
        at = max(0, index_of(list(song.scenes), song.view.selected_scene))
        i = next((i for i in range(at, len(slots)) if not slots[i].has_clip), None)
        if i is None:
            i = len(slots)
            song.create_scene(-1)
    song.view.selected_scene = list(song.scenes)[i]
    return i


def _delete(dev):
    if id_of(dev) is None:
        return                     # Live has put the new one in its place
    holder = parent_of(dev)
    holder.delete_device(index_of(list(holder.devices), dev))


def load_on(song, browser, item, msg):
    """{track, replace | after | before: a device_id, or pad: a note and maybe device_id: the drum rack, or scene}."""
    t = track_of(song, msg.get("track"))
    if not item.is_loadable or is_set(item):
        raise bad("not_loadable")
    if safe(lambda: t.is_frozen, False):
        raise bad("track_frozen")
    place, kind = Place(song, t, msg), kind_of(item)
    as_clip = kind in ("sample", "clip") and hasattr(t, "clip_slots") and not safe(lambda: t.has_midi_input, False)

    import Live
    mode = Live.Track.DeviceInsertMode
    held, scene, new, placed = Held(song), None, None, False
    old_pad = place.rack.view.selected_drum_pad if place.rack is not None else None
    names = {id_of(d): d.name for d in all_devices(song)}
    try:
        place.select(song, mode)
        if as_clip:
            scene = _slot_for(song, t, msg)
        browser.load_item(item)
        new, is_new = _new_one(song, names, place, kind)
        placed = new is not None and place.took(song, new, is_new)
        if placed and is_new and place.how == "replace":
            _delete(place.beside)
    finally:
        safe(lambda: setattr(t.view, "device_insert_mode", mode.default))
        if old_pad is not None:
            safe(lambda: setattr(place.rack.view, "selected_drum_pad", old_pad))
        if new is not None:
            # Live selects it some ms later, unless a device is selected after the load
            safe(lambda: song.view.select_device(new))
        held.back(song)
    home = track_around(song, new) if new is not None else t
    out = {"device_id": None if new is None else known("device", new), "track": ref_of(song, home),
           "track_id": known("track", home), "placed": placed}
    if new is None and scene is not None:
        slot = t.clip_slots[scene]
        out.update(scene=scene, placed=bool(slot.has_clip), clip_id=known("clip", slot.clip) if slot.has_clip else None)
    return out
