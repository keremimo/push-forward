# Edits of the arrangement: move, copy, delete, split and more. Live's API has no call for most of them,
# so all is built from "copy a clip to a place". A copy that lands on another clip cuts it there.
#
# Pieces are made far behind the song (FAR), then copied to where they belong: clips that move over
# each other never eat each other. Far.clean() removes the pieces, also after an error.
#
# Each edit is a generator: it checks everything, yields once, and only then changes one clip at a time
# (yield), so that Live's thread never waits long. Its result: the clips to select, [[track, start, end]].
# Runner makes one undo step of it. Live ends a step with the tick. So an edit is done in one tick, or the step
# begins a tick before the first change: Live joins all changes behind it. One that fails halfway is taken back.
#
# Between two ticks others can change the Set: Live itself, another hack. That can part our undo step in two. So a
# long edit keeps the tracks themselves, not their numbers, and remembers how they were (Far.look). An error, and
# the first undo behind it (Runner.undo), go back until the tracks are like that again, and never further.
#
# A clip is named by track, start and end (beats). Live has no number for a clip that stays.

import bisect
import math
import time

from ..errors import CommandError
from .common import bad, safe, slot_of, to_float, to_int

SAME = 1e-3          # beats: two times are the same
FAR = 40000.0        # pieces are made from here on
SONG_END = 30000.0   # no edit in a song that goes on longer
MAX_CLIPS = 2000     # in one edit
SLICE = 0.08         # seconds of Live's thread in one tick. No gap in the sound with it, on a Push
AT_ONCE = 16         # an edit of more clips takes several ticks
JUMP_TICKS = 32      # so long Live can take to go to a place
BACK_TICKS = 12      # after an edit, so long the song is brought back to where it stood
AGAIN = 4            # ticks until we tell Live once more
SHORTEST = 0.25      # beats, a sixteenth
TRIES = 6            # undo steps an edit can be parted into
NEXT_TICK = object() # yielded: go on in the next tick, not before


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


def _sources(msg, far):
    """[(track index, clip)] of msg["clips"], each once, all on tracks that can be changed."""
    refs = msg.get("clips")
    if not isinstance(refs, list) or not refs:
        raise bad("bad_arg")
    if len(refs) > MAX_CLIPS:
        raise bad("too_many")
    found = {}
    for ref in refs:
        ti, start, clip = far.find(ref)
        found[(ti, start)] = (ti, clip)
    for ti in set(ti for ti, _ in found):
        far.track(ti)
    return [found[k] for k in sorted(found)]


def beats(v):
    """As we tell it. 9 digits: a triplet that comes back to us is still at its place."""
    return round(float(v), 9)


def _ref(ti, clip):
    return [ti, beats(clip.start_time), beats(clip.end_time)]


def _state(clip):
    """All that an edit can change."""
    get = [safe(lambda: getattr(clip, k)) for k in ("muted", "looping", "loop_start", "loop_end", "start_marker", "has_envelopes")]
    return [clip.start_time, clip.end_time] + get


# ---- pieces far behind the song ----
class Far(object):
    def __init__(self, song):
        self._song = song
        self.tracks = list(song.tracks)      # those of the start: a number can name another one later
        self._next = FAR
        self._clips = {}     # track index -> [(start, end, number, clip)] of the start, in order
        self._free = {}      # track index -> a track that can be changed
        self.used = set()
        self.notes = []      # what the edit left out
        self.changes = 0     # made in Live

    # -- checks: before the first change
    def clips(self, ti):
        if ti not in self._clips:
            self._clips[ti] = sorted((float(c.start_time), float(c.end_time), i, c) for i, c in enumerate(_clips(self.tracks[ti])))
        return self._clips[ti]

    def find(self, ref):
        """(track index, start, clip) of [track, start, end]. The Set can have changed since: clip_changed."""
        if not isinstance(ref, list) or len(ref) != 3:
            raise bad("bad_arg")
        ti, start, end = to_int(ref[0]), _number(ref[1]), _number(ref[2])
        if 0 <= ti < len(self.tracks):
            clips = self.clips(ti)
            for a, b, _, c in clips[bisect.bisect_left(clips, (start - SAME,)):]:
                if a > start + SAME:
                    break
                if _same(a, start) and _same(b, end):
                    return ti, a, c
        raise bad("clip_changed")

    def track(self, ti):
        """The track, if its clips can be changed now."""
        if ti not in self._free:
            if not 0 <= ti < len(self.tracks) or safe(lambda: self.tracks[ti].is_foldable, False):
                raise bad("bad_target")
            t = self.tracks[ti]
            if safe(lambda: t.is_frozen, False):
                raise bad("track_frozen")
            if self._song.is_playing and safe(lambda: self._song.record_mode, False) and safe(lambda: t.arm, False):
                raise bad("recording")
            if any(end > SONG_END for _, end, _, _ in self.clips(ti)):
                raise bad("song_too_long")
            self._free[ti] = t
        return self._free[ti]

    def off(self, ti, start, end):
        """How far a new clip there is off the edge that it must meet: a client knows only rounded beats, and a
        hair of overlap would cut the neighbour. 0 if there is none."""
        clips = self.clips(ti)
        i = bisect.bisect_left(clips, (start,))
        near = [0.0] + [e for c in clips[max(0, i - 1):i + 1] for e in c[:2]]
        j = bisect.bisect_left(clips, (end - SAME,))
        return next((e - start for e in near if _same(e, start)), None) or next((c[0] - end for c in clips[j:j + 1] if _same(c[0], end)), 0.0)

    def look(self):
        """How all is that this edit can change."""
        tracks = [safe(lambda: [_state(c) for c in t.arrangement_clips]) for _, t in sorted(self._free.items())]
        return tracks, [(q.time, q.name) for q in self._song.cue_points]

    # -- changes
    def lay(self, ti, clip, at):
        """Puts a copy of the clip at beat at. It cuts what is there."""
        new = self.tracks[ti].duplicate_clip_to_arrangement(clip, at)
        self.changes += 1
        return new

    def remove(self, ti, clip):
        """Deletes the clip and its automation. Live leaves that behind, and the song stays as long as before."""
        clip.clear_all_envelopes()
        self.changes += 1
        self.tracks[ti].delete_clip(clip)

    def place(self, ti, piece, to, at):
        """Brings a piece of track ti to track to, beat at."""
        new = self.lay(to, piece, at)
        self.remove(ti, piece)
        return new

    def part(self, ti, clip, a=None, b=None):
        """A copy of the clip from beat a to beat b of the song, far behind the song on the same track."""
        start, end = float(clip.start_time), float(clip.end_time)
        a = start if a is None else max(a, start)
        b = end if b is None else min(b, end)
        n = end - start
        at = self._next + n            # room for the cover before it
        self._next = at + 2 * n + 1
        self.used.add(ti)
        whole = self.lay(ti, clip, at)
        if a - start <= SAME and end - b <= SAME:
            return whole
        if not _same(whole.end_time - whole.start_time, n):
            raise bad("not_warped")    # the tempo is another one there, so is the length: we would cut at a wrong place
        if a - start > SAME:           # the same clip once more, over what is before a
            self.lay(ti, clip, at - n + (a - start))
        if end - b > SAME:             # and over what is after b
            self.lay(ti, clip, at + (b - start))
        for c in self.tracks[ti].arrangement_clips:
            if _same(c.start_time, at + (a - start)):
                return c
        raise RuntimeError("the piece is not there")

    def clean(self):
        """Removes all pieces. One that Live refuses gets a second try, then we say so."""
        def pieces():
            return [(ti, c) for ti in self.used for c in _clips(self.tracks[ti]) if safe(lambda: c.end_time > SONG_END, False)]
        for _ in range(2):
            for ti, c in pieces():
                safe(c.clear_all_envelopes)
                safe(lambda: self.tracks[ti].delete_clip(c))
                self.changes += 1
        if pieces() and "pieces_left" not in self.notes:
            self.notes.append("pieces_left")


# ---- edits ----
def _pause(clips):
    """What an edit yields behind its checks."""
    return NEXT_TICK if len(clips) > AT_ONCE else None


def _shift(song, msg, far, keep):
    clips = _sources(msg, far)
    by, over = _number(msg.get("by", 0.0)), to_int(msg.get("tracks", 0))
    for ti, c in clips:
        target = far.track(ti + over)
        if bool(c.is_midi_clip) != bool(target.has_midi_input):
            raise bad("wrong_track_kind")
        if c.start_time + by < -SAME:
            raise bad("bad_arg")
        if c.end_time + by > SONG_END:
            raise bad("song_too_long")
    by += next((d for d in (far.off(ti + over, c.start_time + by, c.end_time + by) for ti, c in clips) if d), 0.0)
    yield _pause(clips)
    pieces = []
    for ti, c in clips:
        pieces.append((ti, far.part(ti, c), max(0.0, float(c.start_time) + by)))
        yield
    if not keep:
        for ti, c in clips:
            far.remove(ti, c)
            yield
    placed = []
    for ti, piece, start in pieces:
        placed.append(_ref(ti + over, far.place(ti, piece, ti + over, start)))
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
    clips = _sources(msg, far)
    yield _pause(clips)
    for ti, c in clips:
        far.remove(ti, c)
        yield
    return []


def split(song, msg, far):
    """{clips, at: beat}. Selects the right pieces."""
    clips, at = _sources(msg, far), _number(msg.get("at"))
    if any(at - c.start_time < SAME or c.end_time - at < SAME for _, c in clips):
        raise bad("bad_arg")
    yield _pause(clips)
    right = []
    for ti, c in clips:
        right.append(_ref(ti, far.place(ti, far.part(ti, c, at), ti, at)))
        yield
    return right


def _set_length(clip, n, far):
    """Only without loop does loop_end set the length. Then the loop is put back as it was."""
    was, a, b, m = clip.looping, clip.loop_start, clip.loop_end, clip.start_marker
    if was:
        clip.looping = False
        far.changes += 1
    clip.loop_end = clip.loop_start + n
    far.changes += 1
    if not was:
        return
    clip.looping = True
    if b > clip.loop_start:      # Live refuses an end before the start, so the order counts
        clip.loop_end = b
        clip.loop_start = a
    else:
        clip.loop_start = a
        clip.loop_end = b
    clip.start_marker = m


def length(song, msg, far):
    """{clips, by: beats}. A longer clip ends where the next one starts, as in Live."""
    clips, by = _sources(msg, far), _number(msg.get("by"))
    if abs(by) < SAME:
        yield
        return [_ref(ti, c) for ti, c in clips]
    no_warp = [bool(c.is_audio_clip) and not c.warping for _, c in clips]   # there Live counts in seconds
    if any(c.end_time - c.start_time + by < SHORTEST - SAME for _, c in clips):
        raise bad("bad_arg")
    if any(c.end_time + by > SONG_END for _, c in clips):
        raise bad("song_too_long")
    if by > 0 and any(no_warp):
        raise bad("not_warped")
    yield _pause(clips)
    for (ti, c), seconds in zip(clips, no_warp):
        if seconds:
            _cut_out(ti, c, c.end_time + by, c.end_time, far)
        else:
            _set_length(c, c.end_time - c.start_time + by, far)
        yield
    return [_ref(ti, c) for ti, c in clips]


def mute(song, msg, far):
    """{clips, on}"""
    clips, on = _sources(msg, far), msg.get("on")
    if not isinstance(on, bool):
        raise bad("bad_arg")
    yield _pause(clips)
    for _, c in clips:
        if bool(c.muted) != on:
            c.muted = on
            far.changes += 1
        yield
    return [_ref(ti, c) for ti, c in clips]


def _place_for(far, ti, midi, start, n):
    """(track, start), if a new clip can go there."""
    target = far.track(ti)
    if bool(target.has_midi_input) != midi:
        raise bad("wrong_track_kind")
    if start < 0:
        raise bad("bad_arg")
    if start + n > SONG_END:
        raise bad("song_too_long")
    return target, start + far.off(ti, start, start + n)


def make(song, msg, far):
    """{track, start, length}: an empty MIDI clip."""
    ti, start, n = to_int(msg.get("track")), _number(msg.get("start")), _number(msg.get("length"))
    if n < SHORTEST:
        raise bad("bad_arg")
    target, start = _place_for(far, ti, True, start, n)
    yield
    clip = target.create_midi_clip(start, n)
    far.changes += 1
    return [_ref(ti, clip)]


def place(song, msg, far):
    """{track, scene, to_track, start}: a Session clip into the arrangement."""
    slot, ti, start = slot_of(song, msg), to_int(msg.get("to_track")), _number(msg.get("start"))
    if not slot.has_clip:
        raise bad("no_clip")
    clip = slot.clip
    _, start = _place_for(far, ti, bool(clip.is_midi_clip), start, float(clip.length))
    yield
    return [_ref(ti, far.lay(ti, clip, start))]


# ---- sections: a piece of the song on all tracks ----
def _in(far, a, b):
    """[(track index, clip)] of all clips that sound between a and b, on tracks that can be changed."""
    found = []
    for ti in range(len(far.tracks)):
        here = [c for start, end, _, c in far.clips(ti) if start < b - SAME and end > a + SAME]
        if here:
            far.track(ti)
            found += [(ti, c) for c in here]
    if len(found) > MAX_CLIPS:
        raise bad("too_many")
    return found


def _cut_out(ti, clip, a, b, far):
    """Takes beats a to b out of the clip. What is outside stays."""
    if clip.start_time < a - SAME or clip.end_time > b + SAME:
        at = max(a, float(clip.start_time))
        clip = far.place(ti, far.part(ti, clip, a, b), ti, at)
    far.remove(ti, clip)


def _range(msg):
    a, b = _number(msg.get("start")), _number(msg.get("end"))
    if a < 0 or b - a < SHORTEST:
        raise bad("bad_arg")
    return a, b


def section_clear(song, msg, far):
    """{start, end}"""
    a, b = _range(msg)
    clips = _in(far, a, b)
    yield _pause(clips)
    for ti, c in clips:
        _cut_out(ti, c, a, b, far)
        yield
    return []


def section_copy(song, msg, far):
    """{start, end, to, name}. What is there on any track goes. name: of the locator, "" for none."""
    a, b = _range(msg)
    to, name = _number(msg.get("to")), str(msg.get("name") or "")
    n = b - a
    if to < 0 or (to < b - SAME and to + n > a + SAME):
        raise bad("bad_arg")
    if to + n > SONG_END:
        raise bad("song_too_long")
    clips, old = _in(far, a, b), _in(far, to, to + n)
    yield NEXT_TICK if name else _pause(clips + old)
    pieces = []
    for ti, c in clips:
        pieces.append((ti, far.part(ti, c, a, b), to + max(0.0, float(c.start_time) - a)))
        yield
    for ti, c in old:
        _cut_out(ti, c, to, to + n, far)
        yield
    placed = []
    for ti, piece, start in pieces:
        placed.append(_ref(ti, far.place(ti, piece, ti, start)))
        yield
    if name:
        gone = [q.time for q in song.cue_points if to + SAME < q.time < to + n - SAME]
        yield from _cues(song, gone, to, name, far)
    return placed


# ---- locators ----
def _cue_at(song, at):
    return next((q for q in song.cue_points if _same(q.time, at)), None)


def _sixteenth(beat):
    """Where Live puts a new locator."""
    return int(beat * 4 + 0.5) / 4.0        # a half goes up


def _cues(song, gone, at, name, far):
    """Removes the locators at the times in gone, and adds one. Live has one call for both, for the
    1/16 nearest to where the song stands, and it stands there only some ticks after we said so."""
    at = None if at is None else _sixteenth(at)
    for beat in gone + ([] if at is None or _cue_at(song, at) else [at]):
        for i in range(JUMP_TICKS):
            if song.is_playing:            # it would jump
                far.notes.append("no_locator")
                return
            if _same(song.current_song_time, beat):
                break
            if i % AGAIN == 0:             # each time it starts to wait anew
                song.current_song_time = beat
            yield NEXT_TICK
        else:
            raise RuntimeError("the song does not go to beat %s" % beat)
        names = {q.time: q.name for q in song.cue_points}
        song.set_or_delete_cue()
        far.changes += 1
        if beat in names and _cue_at(song, beat):     # not on a 1/16: the call was for another place
            song.set_or_delete_cue()
            for q in song.cue_points:
                if q.name != names.get(q.time, q.name):
                    q.name = names[q.time]
    cue = _cue_at(song, at) if at is not None else None
    if cue is not None:
        cue.name = name


def locator(song, msg, far):
    """{at, name}: adds one, or removes the one there."""
    at, name = _number(msg.get("at")), str(msg.get("name") or "")
    if at < 0:
        raise bad("bad_arg")
    if song.is_playing:
        raise bad("playing")
    yield NEXT_TICK
    there = _cue_at(song, at) or _cue_at(song, _sixteenth(at))
    if there:
        beat = there.time              # its own: elsewhere the call would add one
        yield from _cues(song, [beat], None, "", far)
        if _cue_at(song, beat) and "no_locator" not in far.notes:
            raise RuntimeError("Live does not remove the locator at beat %s" % beat)
    else:
        yield from _cues(song, [], at, name, far)
    return []


# ---- one edit at a time, one undo step for each ----
EDITS = {"move": move, "copy": copy, "delete": delete, "split": split, "length": length, "mute": mute,
         "make": make, "place": place, "section_copy": section_copy, "section_clear": section_clear, "locator": locator}


def _groups(song):
    """Live can put many calls into one undo step. Not in its documentation, so ask."""
    return hasattr(song, "begin_undo_step") and hasattr(song, "end_undo_step")


class Runner(object):
    def __init__(self, renew, clock=None, log=None, order=None):
        self._order = order or (lambda song: None)     # a number for the list of tracks
        self._renew = renew        # the song is another one now
        self._clock = clock or time.perf_counter
        self._log = log or (lambda m: None)
        self._step = self._far = self._song = None
        self._begun = False        # the undo step began in this tick
        self._result = None        # the state to tell when all is closed
        self._long = False         # takes more than this tick
        self._stood = None         # (position, start) before the edit
        self._edited = None        # the Set of the last edit
        self._back = 0             # ticks left to bring the song back there
        self._before = None        # how all was, before a long edit
        self._last = None          # (far, before, after) of a long edit
        self._state = {"n": 0, "state": "none", "error": "", "clips": [], "notes": []}

    def state(self, song):
        return self._state

    def busy(self):
        return self._song is not None

    def start(self, song, msg):
        """{op, ...}. A small edit is done in the answer, else the topic "edit" tells when."""
        if self._song is not None:
            raise bad("busy")
        op = msg.get("op")
        fn = EDITS.get(op) if isinstance(op, str) else None
        if fn is None:
            raise bad("bad_arg")
        if "order" in msg and msg["order"] != self._order(song):
            raise bad("clip_changed")      # its track numbers name other tracks now
        far = Far(song)
        step = fn(song, msg, far)
        self._long = next(step) is NEXT_TICK      # the checks. They raise, and nothing has changed
        self._step, self._far, self._song = step, far, song
        self._before = far.look() if self._long else None
        self._last = None
        if not self._back:         # else it still stands where the edit before has put it
            self._stood = song.current_song_time, safe(lambda: song.start_time)
        self._state = {"n": self._state["n"] + 1, "state": "running", "error": "", "clips": [], "notes": []}
        if _groups(song):
            song.begin_undo_step()
        self._begun = self._long
        if not self._long:
            self._go()
        return self._state

    def tick(self, song):
        if self._song is None:
            self._go_back(song)
            return
        if song != self._song:     # another Set was opened, the old one is gone
            self._step = self._far = self._song = self._result = self._last = None
            self._state = dict(self._state, state="failed", error="failed")
        elif self._begun:          # the hub calls this in the tick of the command too
            self._begun = False
        elif self._result is not None:
            self._close()
        else:
            self._go()

    def _go_back(self, song):
        """Live goes to each new clip, some ticks later. Bring it back."""
        if not self._back:
            return
        self._back -= 1
        if song != self._edited or song.is_playing:
            self._back = 0
        elif self._back % AGAIN == 0 and song.current_song_time != self._stood[0]:
            song.current_song_time = self._stood[0]
            if self._stood[1] is not None:
                safe(lambda: setattr(song, "start_time", self._stood[1]))     # the line before has set it too

    def _go(self):
        t0 = self._clock()
        try:
            while next(self._step) is not NEXT_TICK:
                if self._long and self._clock() - t0 >= SLICE:
                    return
        except StopIteration as done:
            self._end(clips=done.value)
        except Exception as e:
            self._log("PushHack: arrangement edit failed: %r" % (e,))
            self._end(error=e.code if isinstance(e, CommandError) else "failed")

    def _end(self, clips=(), error=""):
        far = self._far
        self._step = None
        self._result = dict(self._state, state="failed" if error else "done", error=error, clips=list(clips), notes=far.notes)
        try:
            far.clean()
        finally:
            if _groups(self._song):
                safe(self._song.end_undo_step)
            if not self._long:         # else in the next tick: a step parts all of its tick from what was before
                self._close()

    def _close(self):
        song, far, result = self._song, self._far, self._result
        self._far = self._song = self._result = None
        self._edited, self._back = song, BACK_TICKS
        if result["clips"] and list(song.tracks) != far.tracks:
            result["clips"] = []       # their numbers name other tracks now
        if _groups(song):
            if result["error"] and self._long:
                self._take_back(song, far, self._before)
                far.clean()
            elif result["error"] and far.changes:   # none made: that would take back what the user did
                safe(song.undo)
            elif self._long:           # what comes next is not a part of this
                safe(song.begin_undo_step)
                safe(song.end_undo_step)
                self._last = far, self._before, far.look()
        if far.notes:
            self._log("PushHack: arrangement edit: %s" % ", ".join(far.notes))
        self._state = result
        self._renew()

    def _take_back(self, song, far, before, done=0):
        """Undo until all is as before. done: how often already. If it never is, only the first undo counts."""
        n = done
        while far.look() != before:
            if n >= TRIES or not safe(lambda: song.can_undo, False):
                for _ in range(n - 1):
                    safe(song.redo)
                return
            song.undo()
            n += 1

    def undo(self, song):
        """Live's undo. A long edit that somebody's change has parted goes back as one."""
        if self.busy():
            raise bad("busy")
        far, before, after = self._last or (None, None, None)
        ours = self._last is not None and song == self._edited and far.look() == after
        song.undo()
        if ours and far.look() != after:       # else it was something else that went back
            self._take_back(song, far, before, 1)
