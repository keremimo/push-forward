# Edits of the arrangement: move, copy, delete, split and more. Live's API has no call for most of them,
# so all is built from "copy a clip to a place". A copy that lands on another clip cuts it there.
#
# Pieces are made far behind the song (FAR), then copied to where they belong: clips that move over
# each other never eat each other. Far.clean() removes the pieces, also after an error.
#
# Each edit is a generator: it checks everything before the first change, then does one clip at a time
# (yield), so that Live's thread never waits long. Its result: the clips to select, [[track, start, end]].
#
# A clip is named by track, start and end (beats). Live has no number for a clip that stays.

import math

from .common import bad, safe, to_float, to_int

SAME = 1e-3          # beats: two times are the same
FAR = 40000.0        # pieces are made from here on
SONG_END = 30000.0   # no edit in a song that goes on longer
MAX_CLIPS = 2000     # in one edit


# ---- checks ----
def _number(value):
    v = to_float(value)
    if not math.isfinite(v):
        raise bad("bad_arg")
    return v


def _clips(track):
    return safe(lambda: list(track.arrangement_clips), [])


def _same(a, b):
    return abs(float(a) - float(b)) < SAME


def find(song, ref):
    """(track index, clip) of [track, start, end]. The Set can have changed since: clip_changed."""
    if not isinstance(ref, list) or len(ref) != 3:
        raise bad("bad_arg")
    ti, start, end = to_int(ref[0]), _number(ref[1]), _number(ref[2])
    tracks = list(song.tracks)
    if 0 <= ti < len(tracks):
        for c in _clips(tracks[ti]):
            if _same(c.start_time, start) and _same(c.end_time, end):
                return ti, c
    raise bad("clip_changed")


def _can_edit(song, ti):
    """The track, if its clips can be changed now."""
    tracks = list(song.tracks)
    if not 0 <= ti < len(tracks) or safe(lambda: tracks[ti].is_foldable, False):
        raise bad("bad_target")
    t = tracks[ti]
    if safe(lambda: t.is_frozen, False):
        raise bad("track_frozen")
    if song.is_playing and safe(lambda: song.record_mode, False) and safe(lambda: t.arm, False):
        raise bad("recording")
    if any(c.end_time > SONG_END for c in _clips(t)):
        raise bad("song_too_long")
    return t


def _sources(song, msg):
    """[(track index, clip)] of msg["clips"], each once, all on tracks that can be changed."""
    refs = msg.get("clips")
    if not isinstance(refs, list) or not refs:
        raise bad("bad_arg")
    if len(refs) > MAX_CLIPS:
        raise bad("too_many")
    found = {}
    for ref in refs:
        ti, clip = find(song, ref)
        found[(ti, float(clip.start_time))] = (ti, clip)
    for ti in set(ti for ti, _ in found):
        _can_edit(song, ti)
    return [found[k] for k in sorted(found)]


def _ref(ti, clip):
    return [ti, round(float(clip.start_time), 4), round(float(clip.end_time), 4)]


# ---- pieces far behind the song ----
class Far(object):
    def __init__(self, song):
        self._song = song
        self._next = FAR
        self._used = set()

    def part(self, ti, clip, a=None, b=None):
        """A copy of the clip from beat a to beat b of the song, far behind the song on the same track."""
        track = self._song.tracks[ti]
        start, end = float(clip.start_time), float(clip.end_time)
        a = start if a is None else max(a, start)
        b = end if b is None else min(b, end)
        n = end - start
        at = self._next + n            # room for the cover before it
        self._next = at + 2 * n + 1
        self._used.add(ti)
        track.duplicate_clip_to_arrangement(clip, at)
        if a - start > SAME:           # the same clip once more, over what is before a
            track.duplicate_clip_to_arrangement(clip, at - n + (a - start))
        if end - b > SAME:             # and over what is after b
            track.duplicate_clip_to_arrangement(clip, at + (b - start))
        for c in track.arrangement_clips:
            if _same(c.start_time, at + (a - start)):
                return c
        raise RuntimeError("the piece is not there")

    def clean(self):
        """Removes all pieces. One that Live refuses gets a second try."""
        for _ in range(2):
            for ti in self._used:
                track = self._song.tracks[ti]
                for c in _clips(track):
                    if c.end_time > SONG_END:
                        safe(lambda: track.delete_clip(c))


# ---- edits ----
def _shift(song, msg, far, keep):
    clips = _sources(song, msg)
    by, over = _number(msg.get("by", 0.0)), to_int(msg.get("tracks", 0))
    for ti, c in clips:
        target = _can_edit(song, ti + over)
        if bool(c.is_midi_clip) != bool(target.has_midi_input):
            raise bad("wrong_track_kind")
        if c.start_time + by < 0:
            raise bad("bad_arg")
        if c.end_time + by > SONG_END:
            raise bad("song_too_long")
    pieces = []
    for ti, c in clips:
        pieces.append((ti + over, float(c.start_time) + by, far.part(ti, c)))
        yield
    if not keep:
        for ti, c in clips:
            song.tracks[ti].delete_clip(c)
            yield
    placed = []
    for ti, start, piece in pieces:
        placed.append(_ref(ti, song.tracks[ti].duplicate_clip_to_arrangement(piece, start)))
        yield
    return placed


def move(song, msg, far):
    """{clips, by: beats, tracks: how many tracks down}"""
    return _shift(song, msg, far, False)


def copy(song, msg, far):
    """As move, and the clips stay. A copy replaces what is under it."""
    return _shift(song, msg, far, True)


def delete(song, msg, far):
    """{clips}"""
    for ti, c in _sources(song, msg):
        song.tracks[ti].delete_clip(c)
        yield
    return []


def split(song, msg, far):
    """{clips, at: beat}. Selects the right pieces."""
    clips, at = _sources(song, msg), _number(msg.get("at"))
    if any(at - c.start_time < SAME or c.end_time - at < SAME for _, c in clips):
        raise bad("bad_arg")
    right = []
    for ti, c in clips:
        right.append(_ref(ti, song.tracks[ti].duplicate_clip_to_arrangement(far.part(ti, c, at), at)))
        yield
    return right
