# play: an add-on with pads of its own plays a track of its own. The track's
# input is the add-on's MIDI port while it plays, and then what it was before.
# One track at a time.
#
# `take` is a lease: the client says it again every 2 seconds or so. Nobody
# says it any more (pulled out, killed): the script gives the track back.
#
# How the notes sound, seen on a Push (Live 13.0b32):
#   implicit_arm   nothing: it only takes notes from a control surface's port
#   monitor In     they sound, but the track's own clips are silent
#   arm            they sound with the clips and are recorded, but Push takes
#                  the implicit_arm away from the track selected there
# So: monitor In, and arm only while a clip runs on the track. Then the track
# selected on Push gets its implicit_arm back from us.
#
# What was there before is on the track too, in the Set: a Set that is saved
# while somebody plays and opened later gets its input back.

import time

from ..errors import CommandError
from .common import bad, id_of, index_of, safe, track_of
from .track import _apply_routing, _available, _names, _find, kind_of, ref_of

clock = time.monotonic

LEASE = 5.0
SWEEP = 50              # ticks between two looks for tracks nobody plays
MARK = "pushhack.play"
REST = 10               # ticks without a clip before arm goes: no change in a short gap
MONITOR_IN, MONITOR_AUTO = 0, 1


def _input(t):
    return {"type": safe(lambda: t.input_routing_type.display_name, ""),
            "channel": safe(lambda: t.input_routing_channel.display_name, "")}


def _also(song, track, port):
    """Other MIDI tracks that sound with it: they hear all ports, or this one."""
    out = []
    for t in song.tracks:
        if t == track or not safe(lambda: t.has_midi_input, False):
            continue
        hears = safe(lambda: t.arm, False) \
            or safe(lambda: int(t.current_monitoring_state)) == MONITOR_IN
        if hears and _input(t)["type"] in ("All Ins", port):
            out.append(ref_of(song, t))
    return out


def _clip_runs(song, t):
    if not song.is_playing:
        return False
    slot = safe(lambda: t.playing_slot_index, -2)
    if slot >= 0 or safe(lambda: t.fired_slot_index, -1) >= 0:
        return True
    return slot == -1 and bool(safe(lambda: len(t.arrangement_clips), 0))


class Play(object):
    def __init__(self):
        self._track = None      # who has our input now
        self._port = ""
        self._before = None
        self._rest = 0          # ticks until arm goes. 0: monitor In
        self._until = 0.0
        self._ticks = 0

    def _put_back(self, t, before, port):
        # another input than ours is there: the user picked it, it stays
        if _input(t)["type"] == port:
            types = _available(t, "input", "types") or []
            kind = _find(types, before.get("type", "")) or (types[0] if types else None)
            if kind is not None:
                t.input_routing_type = kind
                chan = _find(_available(t, "input", "channels") or [], before.get("channel", ""))
                if chan is not None:
                    t.input_routing_channel = chan
        t.arm = bool(before.get("arm", False))
        t.current_monitoring_state = before.get("monitoring", MONITOR_AUTO)
        safe(lambda: t.set_data(MARK, None))

    def _give(self, song):
        t, self._track = self._track, None
        if t is None or index_of(list(song.tracks), t) < 0:
            return False        # deleted, or another Set
        self._put_back(t, self._before, self._port)
        return True

    def _set_way(self, song, t):
        """Monitor In or arm, as the clips of the track need it."""
        if _clip_runs(song, t):
            if not self._rest:
                t.current_monitoring_state = MONITOR_AUTO
            self._rest = REST
        elif self._rest:
            self._rest -= 1
            if not self._rest:
                t.arm = False
                t.current_monitoring_state = MONITOR_IN
        if not self._rest:
            return
        if not t.arm:           # also when Push armed another track and ours went off
            t.arm = True
        sel = song.view.selected_track
        if sel == t or not safe(lambda: sel.has_midi_input and sel.can_be_armed and not sel.implicit_arm, False):
            return
        if not any(x != t and safe(lambda: x.arm, False) for x in song.tracks):
            sel.implicit_arm = True

    def take(self, song, msg):
        t, port = track_of(song, msg.get("track")), msg.get("input")
        if not isinstance(port, str) or not port:
            raise bad("bad_arg")
        if kind_of(song, t) != "midi":
            raise bad("wrong_track_kind")
        if safe(lambda: t.is_frozen, False):
            raise bad("track_frozen")
        if not (t == self._track and port == self._port and _input(t)["type"] == port):
            types = _available(t, "input", "types") or []
            if _find(types, port) is None:
                raise CommandError("bad_routing", {"side": "input", "what": "type", "want": [port],
                                                   "options": _names(types), "changed": []})
            self._give(song)
            before = _input(t)
            old = safe(lambda: t.get_data(MARK, None))
            keep = {"arm": bool(t.arm), "monitoring": int(t.current_monitoring_state)}
            if isinstance(old, dict):       # ours from a saved Set
                keep = {k: old.get(k, keep[k]) for k in keep}
                if before["type"] == port:
                    before = {"type": old.get("type", ""), "channel": old.get("channel", "")}
            self._track, self._port, self._rest = t, port, 0
            self._before = dict(before, **keep)
            # first the mark: Live can end between the two
            safe(lambda: t.set_data(MARK, dict(self._before, port=port)))
            _apply_routing(t, "midi", {"input_type": port})
            t.arm = False
            t.current_monitoring_state = MONITOR_IN
            self._set_way(song, t)
        self._until = clock() + LEASE
        return {"track": ref_of(song, t), "id": id_of(t), "before": {k: self._before[k] for k in ("type", "channel")},
                "also": _also(song, t, port)}

    def give(self, song, msg):
        return {"given": self._give(song)}

    def tick(self, song):
        if self._track is not None and clock() > self._until:
            self._give(song)
        if self._track is not None and index_of(list(song.tracks), self._track) >= 0:
            self._set_way(song, self._track)
        self._ticks += 1
        if self._ticks % SWEEP:
            return
        for t in song.tracks:
            if t == self._track:
                continue
            old = safe(lambda: t.get_data(MARK, None))
            if isinstance(old, dict):
                self._put_back(t, old, old.get("port", ""))


def register(reg):
    p = Play()
    reg.command("play", "take", p.take)
    reg.command("play", "give", p.give)
    reg.on_tick(p.tick)
