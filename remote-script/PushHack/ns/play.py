# play: an add-on with pads of its own plays a track of its own. The track's
# input is the add-on's MIDI port while it plays, and then what it was before.
# One track at a time.
#
# `take` is a lease: the client says it again every 2 seconds or so. Nobody
# says it any more (pulled out, killed): the script gives the track back.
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
MONITOR_IN = 0


def _input(t):
    return {"type": safe(lambda: t.input_routing_type.display_name, ""),
            "channel": safe(lambda: t.input_routing_channel.display_name, "")}


def _also(song, track, port):
    """Other MIDI tracks that sound with it: they hear all ports, or this one."""
    out = []
    for t in song.tracks:
        if t == track or not safe(lambda: t.has_midi_input, False):
            continue
        hears = safe(lambda: t.arm, False) or safe(lambda: t.implicit_arm, False) \
            or safe(lambda: int(t.current_monitoring_state)) == MONITOR_IN
        if hears and _input(t)["type"] in ("All Ins", port):
            out.append(ref_of(song, t))
    return out


class Play(object):
    def __init__(self):
        self._track = None      # who has our input now
        self._port = ""
        self._before = None
        self._armed = False     # its implicit_arm before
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
        safe(lambda: t.set_data(MARK, None))

    def _give(self, song):
        t, self._track = self._track, None
        if t is None or index_of(list(song.tracks), t) < 0:
            return False        # deleted, or another Set
        try:
            self._put_back(t, self._before, self._port)
        finally:
            t.implicit_arm = self._armed
        return True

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
            if before["type"] == port and isinstance(old, dict):
                before = {"type": old.get("type", ""), "channel": old.get("channel", "")}
            self._track, self._port, self._before = t, port, before
            self._armed = bool(safe(lambda: t.implicit_arm, False))
            # first the mark: Live can end between the two
            safe(lambda: t.set_data(MARK, dict(before, port=port)))
            _apply_routing(t, "midi", {"input_type": port})
            t.implicit_arm = True
        self._until = clock() + LEASE
        return {"track": ref_of(song, t), "id": id_of(t), "before": self._before,
                "also": _also(song, t, port)}

    def give(self, song, msg):
        return {"given": self._give(song)}

    def tick(self, song):
        if self._track is not None and clock() > self._until:
            self._give(song)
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
