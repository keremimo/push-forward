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
# Both on one track: with our port alone it does not hear the Push, and Push's script does not arm it, so the pads there
# are dark. Then it has "All Ins", which hears both, as long as it is selected.
#
# Each input that we set ends Redo, and an Undo can bring it back or take it away: see past. A track that a person
# selects gets it at once all the same, two sounds for one note are worse. One that an Undo selected waits.
#
# What was there before is on the track too, in the Set: a Set that is saved
# while somebody plays and opened later gets its inputs back. After a crash Live does its history again: our inputs are
# in it, the marks are not. So the first take in a Set takes our input away from all other tracks: see _recovered.

import time

from ..errors import CommandError
from .born import born
from .common import bad, id_of, index_of, safe, track_of
from .hold import hold
from .past import Past, input_of
from .track import _apply_routing, _available, _names, _find, kind_of, ref_of

clock = time.monotonic

LEASE = 5.0
SWEEP = 50              # ticks between two looks for tracks nobody plays
MARK = "pushhack.play"
MOVES = 0.25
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
    if _input(t)["type"] in (port, "") and _input(t) != before:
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

    def _may(self, song, x):
        """Each change ends Redo: a second time only when the track is used, or Redo is over anyway."""
        return not x.back or not song.can_redo or song.view.selected_track == x.track

    def waits(self, song):
        return any(self._may(song, x) for x in self._undone)

    def put_back(self, song, held):
        """Not at once, but in the sweep."""
        undone, self._undone = self._undone, []
        for x in undone:
            if id_of(x.track) is None or held(x.track):
                continue
            if input_of(x.track) != x.port:          # Redo took it away again
                self.add(x)
            elif not self._may(song, x):
                self._undone.append(x)
            else:
                x.back = True
                safe(lambda: _put_back(x.track, x.before, x.port))
                self.add(x)


class Mended(object):
    """A track that got its input back after a crash: an Undo can take that back."""

    def __init__(self, t, port):
        self.track, self.port, self.before, self.back = t, port, {"type": "", "channel": ""}, False


class Loan(object):
    """A track with an input of ours, and what it had before. Shared: the Push plays it too."""

    def __init__(self, t, port, given=None, shared=False):
        before = _input(t)
        old = safe(lambda: t.get_data(MARK, None))
        if isinstance(old, dict) and before["type"] in (old.get("port"), ""):
            before = {"type": old.get("type", ""), "channel": old.get("channel", "")}
        elif before["type"] == port:
            before = (given and given.before(t, port)) or {"type": "", "channel": ""}      # "": Live's first, All Ins
        self.track, self.port, self.before = t, port, before
        self.back = self.undone = False
        self.share(shared)

    def share(self, on):
        self.shared = on and self.can_share()
        self.now = ALL_INS if self.shared else self.port
        t = self.track
        # first the mark: Live can end between the two
        safe(lambda: t.set_data(MARK, dict(self.before, port=self.now)))
        if not self.shared:
            _apply_routing(t, "midi", {"input_type": self.port})
            return
        # what is there already is no change: Live would have it in its Undo
        if _input(t)["type"] != ALL_INS:
            _apply_routing(t, "midi", {"input_type": ALL_INS})
        channels = _available(t, "input", "channels") or []
        if channels and _input(t)["channel"] != channels[0].display_name:
            t.input_routing_channel = channels[0]

    def can_share(self):
        """Not if it had another input: the Push did not play it before either."""
        return self.before["type"] in (ALL_INS, FROM_PUSH, "")

    def holds(self, t):
        return t == self.track

    def intact(self):
        return _input(self.track)["type"] == self.now

    def end(self, song):
        """False: the track is deleted, or another Set is open."""
        if index_of(list(song.tracks), self.track) < 0:
            return False
        kind = _input(self.track)["type"]
        _put_back(self.track, self.before, kind if kind == self.now else self.port)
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


def _shape(song):
    return [(id_of(t), len(safe(lambda: t.devices, ()))) for t in song.tracks]


class Picked(object):
    """Who moved the selection: a person, or an Undo or a Redo? Live does not say. It moves it when tracks or devices
    come or go, up to 30 ms later."""

    def __init__(self):
        self.asked = False          # a client asked for the Undo
        self._track = None
        self._shape = None          # while there is a Redo
        self._by_undo = False
        self._until = 0.0           # so long it is the Undo that moves it

    def waits(self, song):
        """The selection was moved by an Undo, and Redo is there still."""
        track, shape = song.view.selected_track, _shape(song) if song.can_redo else None
        if self.asked or shape != self._shape:
            self._until = clock() + MOVES
        if self._track is None or shape is None:
            self._by_undo = False
        elif track != self._track:
            self._by_undo = clock() < self._until
        self._track, self._shape, self.asked = track, shape, False
        return self._by_undo


class Play(object):
    def __init__(self, reg):
        self._past = Past(reg)
        self.forget()

    def forget(self):
        self._own = None        # the track that we play
        self._push = None       # the one selected on Push, kept apart from our notes
        self._apart = True
        self._until = 0.0
        self._ticks = 0
        self._first = True      # no take yet in this Set
        self._given = Given()
        self._picked = Picked()
        self._past.forget()

    def _held(self, t):
        return any(x is not None and x.holds(t) for x in (self._own, self._push))

    def _end_push(self, song):
        loan, self._push = self._push, None
        if loan is not None and loan.end(song):
            self._given.add(loan)

    def _give(self, song):
        self._end_push(song)
        hold.look(song)         # a recording goes on
        loan, self._own = self._own, None
        self._picked = Picked()
        if loan is None or not loan.end(song):
            return False
        self._given.add(loan)
        if song.view.selected_track != loan.track:      # else it is Push's
            loan.track.implicit_arm = False
        return True

    def track(self):
        return self._own.track if self._own is not None else None

    def _see(self, song):
        """Before a change of ours ends Redo: was it an Undo that took the input of the Push's track away?"""
        if self._push is not None and song.can_redo and not self._push.intact():
            self._push.undone = True

    def _look(self, song):
        """Holds what Push changes: our implicit_arm, and which track is selected."""
        own = self._own.track
        if index_of(list(song.tracks), own) < 0:
            return
        if not own.implicit_arm:
            own.implicit_arm = True
        if self._picked.waits(song):
            return
        sel, loan = song.view.selected_track, self._push
        shared = sel == own and self._own.can_share()
        if not self._own.intact():          # the user picked another input, or an Undo did: the next take looks at that
            shared = self._own.shared
        if loan is not None and self._apart and loan.holds(sel):
            # it has another input than ours: an Undo did that, or the user picked it, and then no second try
            if loan.intact() or not loan.undone or song.can_redo:
                return
            loan = self._push = None
        to = sel if self._apart and sel != own and kind_of(song, sel) == "midi" and input_of(sel) == ALL_INS \
            and _has(sel, FROM_PUSH) else None
        if to is not None and born.is_new(to):
            return
        if loan is not None or to is not None or shared != self._own.shared:
            self._past.set(song, lambda: self._lend(song, to, shared))

    def _lend(self, song, to, shared):
        self._end_push(song)
        if shared != self._own.shared:
            self._own.share(shared)
        if to is not None:
            self._push = Loan(to, FROM_PUSH)

    def take(self, song, msg):
        return self._take(song, msg, track_of(song, msg.get("track")))

    def _take(self, song, msg, t):
        port = msg.get("input")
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
            if born.any_new(song):          # other tracks can get an input back with it
                return born.then(song, t, lambda song: self._take(song, msg, t), all_tracks=True)
            self._see(song)
            self._past.set(song, lambda: self._change(song, t, port))
        self._apart = msg.get("apart", True) is not False
        self._until = clock() + LEASE
        self._look(song)
        return {"track": ref_of(song, t), "id": id_of(t), "before": self._own.before,
                "also": _also(song, t, port)}

    def _recovered(self, song, port):
        """Tracks with an input of ours and no mark. Later than the first take it is a pick of the user.
        Push's own port alone can be one too: ours only when our port is there."""
        bare = [(t, _input(t)["type"]) for t in song.tracks
                if safe(lambda: t.has_midi_input, False) and not isinstance(safe(lambda: t.get_data(MARK, None)), dict)]
        return [x for x in bare if x[1] in (port, FROM_PUSH)] if any(kind == port for _, kind in bare) else []

    def _change(self, song, t, port):
        if self._first:
            self._first = False
            for x, kind in self._recovered(song, port):
                if x != t or kind != port:         # t with Push's port: else it would get that one back later
                    safe(lambda: _put_back(x, {}, kind))
                    self._given.add(Mended(x, kind))
        self._give(song)
        self._given.look(song)
        self._own = Loan(t, port, self._given, song.view.selected_track == t)
        self._given.put_back(song, self._held)       # Redo is over now, and it is one step for all

    def give(self, song, msg):
        return {"given": self._past.set(song, lambda: self._give(song))}

    def undone(self, song):
        """A client asked for an Undo or a Redo."""
        self._picked.asked = True
        self._see(song)
        self._past.look(song)

    def tick(self, song):
        self._see(song)
        self._past.look(song)
        if self._own is not None:
            if clock() > self._until:
                self._past.set(song, lambda: self._give(song))
            else:
                self._look(song)
        self._given.look(song)
        self._ticks += 1
        if not self._ticks % SWEEP:
            self._sweep(song)

    def _sweep(self, song):
        left = [t for t in song.tracks if not self._held(t) and not born.is_new(t) and isinstance(safe(lambda: t.get_data(MARK, None)), dict)]
        if left or self._given.waits(song):
            self._past.set(song, lambda: self._tidy(song, left))

    def _tidy(self, song, left):
        self._given.put_back(song, self._held)
        for t in left:
            old = t.get_data(MARK, None)
            safe(lambda: _put_back(t, old, old.get("port", "")))


def register(reg):
    p = Play(reg)
    hold.played = p.track
    reg.command("play", "take", p.take)
    reg.command("play", "give", p.give)
    reg.undone = p.undone
    reg.on_new_set(p.forget)
    reg.on_tick(p.tick)
