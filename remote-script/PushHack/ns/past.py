# past: Undo gets past the inputs that play sets.
#
# Live has each change of an input in its Undo. An Undo then takes back only that, we set it again, and nobody gets
# further. Eight times the same, seen on a Push with Live 13.0b32. So each change is a step of its own, we remember it,
# and when an Undo took it back we go one further: one press, one edit.
#
# Left to Live, the change joins the edit before it, but not always. Only inside a turn of a knob it does join.

from .common import id_of, safe

MAX_STEPS = 32


def input_of(t):
    return safe(lambda: t.input_routing_type.display_name, "")


class _Step(object):
    def __init__(self, moved, alone):
        self.moved, self.alone = moved, alone       # [(track, input before, input after)]; False: a turn is in it too

    def is_there(self):
        return all(input_of(t) == b for t, _, b in self.moved)


class Past(object):
    def __init__(self, reg):
        self._reg = reg
        self._steps = []

    def forget(self):
        self._steps = []

    def set(self, song, change):
        """change() sets inputs, and what it gives comes back."""
        alone = self._reg.part(song)
        tracks = [t for t in song.tracks if safe(lambda: t.has_midi_input, False)]
        before = [input_of(t) for t in tracks]
        try:
            return change()
        finally:
            if alone:
                self._reg.part(song)
            moved = [(t, a, input_of(t)) for t, a in zip(tracks, before) if a != input_of(t)]
            if moved:
                self._steps = self._steps[-(MAX_STEPS - 1):] + [_Step(moved, alone)]

    def _taken(self):
        """How many of the last steps are taken back: all inputs are as before them. More than one: somebody pressed
        Undo again before we looked."""
        now = {}
        for n, step in enumerate(reversed(self._steps), 1):
            now.update((id_of(t), (t, a)) for t, a, _ in step.moved)
            if all(input_of(t) == a for t, a in now.values()):
                return n
        return 0

    def look(self, song):
        """Each tick, and behind an Undo that a client asked for."""
        if self._reg.busy():
            return
        while self._steps and not self._steps[-1].is_there():
            n = self._taken() if song.can_redo else 0
            if not n:                  # somebody picked another input. One press too many is better than one edit
                self.forget()
            ours = sum(x.alone for x in self._steps[-n:])       # presses that took no edit back
            del self._steps[-n:]
            for _ in range(ours):
                if song.can_undo:
                    self._reg.undo(song)
