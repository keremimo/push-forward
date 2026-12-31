# born: tracks that Live has just made.
#
# Another input for such a track ends Live a moment later. Live has to do its own work between the two. Seen on a Push
# with Live 13.0b32, also in an empty Set: 1 ms after it was made Live ends, after 16 ms and more it never did.
# Our commands run on a timer and in the tick, so two of them can be that close, also when the client waits for the
# answer. Output, monitoring and both arms do no harm.
#
# We count ticks, not time: they come through Live's own loop, so when Live is busy we wait longer.

from ..errors import Later
from .common import id_of, safe

TICKS = 2


def _tracks(song):
    return safe(lambda: list(song.tracks) + list(song.return_tracks) + [song.master_track], ())


class Born(object):
    def __init__(self):
        self.forget()

    def forget(self):
        self._seen = None       # number of the track -> (the track, ticks it was there)

    def start(self, song):
        """The first look at a Set: what is there is not new."""
        if self._seen is None:
            self._seen = dict((id_of(t), (t, TICKS)) for t in _tracks(song))

    def is_new(self, t):
        return self._seen is not None and id_of(t) is not None and self._count(t) < TICKS

    def _count(self, t):
        """Live can give the number of a deleted track to the next one."""
        old, n = self._seen.get(id_of(t), (None, 0))
        return n if safe(lambda: old == t, False) else 0

    def any_new(self, song):
        return any(self.is_new(t) for t in _tracks(song))

    def wait(self, t, go=None):
        """Before a command sets the input of t. The command goes on in a later tick: see Later."""
        if self.is_new(t):
            raise Later(go)

    def tick(self, song):
        """After all others in the tick."""
        self._seen = self._seen or {}
        self._seen = dict((id_of(t), (t, min(TICKS, self._count(t) + 1))) for t in _tracks(song))


born = Born()


def register(reg):
    born.forget()
    reg.on_new_set(born.forget)
    reg.start = born.start
    reg.on_tick(born.tick)
