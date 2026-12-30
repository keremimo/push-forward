# play: an add-on with pads of its own plays a track of its own, beside the
# Push. The track's input is the add-on's MIDI port while it plays, and then
# what it was before. One track at a time.
#
# `take` is a lease: the client says it again every 2 seconds or so. Nobody
# says it any more (pulled out, killed): the script gives all back.
#
# The track sounds through implicit_arm, as the one selected on Push does. Not
# arm: Push then takes the implicit_arm away from its own track. Not monitor
# In: the track's clips go silent. Push clears implicit_arm on all other tracks
# each time something is selected or armed, so we look on each tick.
#
# The track selected on Push hears our notes too if its input is "All Ins". So
# it gets Push's own port as input while it is selected and we play.
#
# What was there before is on the track too, in the Set: a Set that is saved
# while somebody plays and opened later gets its inputs back.

import time

from ..errors import CommandError
from .common import bad, id_of, index_of, safe, track_of
from .track import _apply_routing, _available, _names, _find, kind_of, ref_of

clock = time.monotonic

LEASE = 5.0
SWEEP = 50              # ticks between two looks for tracks nobody plays
MARK = "pushhack.play"
MAX_GIVEN = 8
MONITOR_IN = 0
ALL_INS = "All Ins"
FROM_PUSH = "FromPush"


def _input(t):
    return {"type": safe(lambda: t.input_routing_type.display_name, ""),
            "channel": safe(lambda: t.input_routing_channel.display_name, "")}


def _has(t, port):
    return _find(_available(t, "input", "types") or [], port) is not None


def _put_back(t, before, port):
    # another input than ours is there: the user picked it, it stays.
    # No name: our port is gone, the add-on was killed
    if _input(t)["type"] in (port, ""):
        types = _available(t, "input", "types") or []
        kind = _find(types, before.get("type", "")) or (types[0] if types else None)
        if kind is not None:
            t.input_routing_type = kind
            chan = _find(_available(t, "input", "channels") or [], before.get("channel", ""))
            if chan is not None:
                t.input_routing_channel = chan
    safe(lambda: t.set_data(MARK, None))


class Given(object):
    """Loans that are over. Undo in Live brings our input back, but not the mark, and then nobody would give it
    back: the track is silent, or plays only what the add-on sends."""

    def __init__(self):
        self._loans = []
        self._undone = []

    def add(self, loan):
        self._loans = [x for x in self._loans if x.track != loan.track][-(MAX_GIVEN - 1):] + [loan]

    def before(self, t, port):
        """What the track had when it got this input from us. None: we did not, or the user picked it again."""
        return next((x.before for x in self._undone if x.track == t and x.port == port), None)

    def look(self, song):
        """Undo makes Redo possible. A pick of the user ends it."""
        for x in list(self._loans):
            if id_of(x.track) is None:
                self._loans.remove(x)
            elif _input(x.track)["type"] == x.port:
                self._loans.remove(x)
                if song.can_redo:
                    self._undone.append(x)

    def put_back(self, held):
        """Not at once: a change ends Redo."""
        undone, self._undone = self._undone, []
        for x in undone:
            if id_of(x.track) is not None and not held(x.track):
                _put_back(x.track, x.before, x.port)
                self.add(x)


class Loan(object):
    """A track with an input of ours, and what it had before."""

    def __init__(self, t, port, given=None):
        before = _input(t)
        old = safe(lambda: t.get_data(MARK, None))
        if isinstance(old, dict) and before["type"] in (old.get("port"), ""):
            before = {"type": old.get("type", ""), "channel": old.get("channel", "")}
        elif before["type"] == port:
            before = (given and given.before(t, port)) or {"type": "", "channel": ""}      # "": Live's first, All Ins
        self.track, self.port, self.before = t, port, before
        # first the mark: Live can end between the two
        safe(lambda: t.set_data(MARK, dict(before, port=port)))
        _apply_routing(t, "midi", {"input_type": port})

    def holds(self, t):
        return t == self.track

    def intact(self):
        return _input(self.track)["type"] == self.port

    def end(self, song):
        """False: the track is deleted, or another Set is open."""
        if index_of(list(song.tracks), self.track) < 0:
            return False
        _put_back(self.track, self.before, self.port)
        return True


def _also(song, track, port):
    """Other MIDI tracks that sound with it: they hear all ports, or this one."""
    out = []
    for t in song.tracks:
        if t == track or not safe(lambda: t.has_midi_input, False):
            continue
        hears = safe(lambda: t.arm, False) or safe(lambda: t.implicit_arm, False) \
            or safe(lambda: int(t.current_monitoring_state)) == MONITOR_IN
        if hears and _input(t)["type"] in (ALL_INS, port):
            out.append(ref_of(song, t))
    return out


class Play(object):
    def __init__(self):
        self._own = None        # the track that we play
        self._push = None       # the one selected on Push, kept apart from our notes
        self._apart = True
        self._until = 0.0
        self._ticks = 0
        self._given = Given()

    def _end_push(self, song):
        loan, self._push = self._push, None
        if loan is not None and loan.end(song):
            self._given.add(loan)

    def _give(self, song):
        self._end_push(song)
        loan, self._own = self._own, None
        if loan is None or not loan.end(song):
            return False
        self._given.add(loan)
        if song.view.selected_track != loan.track:      # else it is Push's
            loan.track.implicit_arm = False
        return True

    def _look(self, song):
        """Holds what Push changes: our implicit_arm, and which track is selected."""
        own = self._own.track
        if index_of(list(song.tracks), own) < 0:
            return
        if not own.implicit_arm:
            own.implicit_arm = True
        sel = song.view.selected_track
        if self._push is not None and (not self._apart or not self._push.holds(sel)):
            self._end_push(song)
        # one that has a loan and another input: the user picked it, no second try
        if self._apart and self._push is None and sel != own and kind_of(song, sel) == "midi" \
                and _input(sel)["type"] == ALL_INS and _has(sel, FROM_PUSH):
            self._push = Loan(sel, FROM_PUSH)

    def take(self, song, msg):
        t, port = track_of(song, msg.get("track")), msg.get("input")
        if not isinstance(port, str) or not port:
            raise bad("bad_arg")
        if kind_of(song, t) != "midi":
            raise bad("wrong_track_kind")
        if safe(lambda: t.is_frozen, False):
            raise bad("track_frozen")
        own = self._own
        if own is None or not own.holds(t) or own.port != port or not own.intact():
            if not _has(t, port):
                raise CommandError("bad_routing", {
                    "side": "input", "what": "type", "want": [port], "changed": [],
                    "options": _names(_available(t, "input", "types") or [])})
            self._give(song)
            self._given.look(song)
            self._own = Loan(t, port, self._given)
        self._apart = msg.get("apart", True) is not False
        self._until = clock() + LEASE
        self._look(song)
        return {"track": ref_of(song, t), "id": id_of(t), "before": self._own.before,
                "also": _also(song, t, port)}

    def give(self, song, msg):
        return {"given": self._give(song)}

    def tick(self, song):
        if self._own is not None:
            if clock() > self._until:
                self._give(song)
            else:
                self._look(song)
        self._given.look(song)
        self._ticks += 1
        if self._ticks % SWEEP:
            return
        self._given.put_back(lambda t: any(x is not None and x.holds(t) for x in (self._own, self._push)))
        for t in song.tracks:
            if any(x is not None and x.holds(t) for x in (self._own, self._push)):
                continue
            old = safe(lambda: t.get_data(MARK, None))
            if isinstance(old, dict):
                _put_back(t, old, old.get("port", ""))


def register(reg):
    p = Play()
    reg.command("play", "take", p.take)
    reg.command("play", "give", p.give)
    reg.on_tick(p.tick)
