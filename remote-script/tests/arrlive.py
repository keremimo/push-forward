# A made-up arrangement that behaves as Live 12.4.17 did on a Push: a clip put over another one cuts it,
# start_time cannot be set, loop_end sets the length only while the clip does not loop. A new clip takes the
# play position with it. The position changes some ticks after it was set, and to set what it still is does nothing. A deleted clip leaves the end of its automation behind. An undo step ends with the
# tick (next_tick), and changes outside a step become one step, over all ticks until
# the tick of the next begin: that parts all changes of its own tick from those before.
import copy

BEATS_A_SECOND = 2.0      # 120 BPM
LAST_BEAT = 1576800.0
JUMP = 3                  # ticks


def spans(track):
    return [(c.start_time, c.end_time) for c in track.arrangement_clips]


class ArrClip(object):
    def __init__(self, track, start, end, midi=True, name="", color=0):
        self._track, self._start, self._end = track, float(start), float(end)
        self._v = {"looping": True, "loop_start": 0.0, "loop_end": self._end - self._start,
                   "start_marker": 0.0, "end_marker": self._end - self._start, "warping": True,
                   "muted": False, "name": name, "color": color}
        self.is_midi_clip, self.is_audio_clip = midi, not midi
        self.is_recording = False
        self.has_envelopes = False
        self.gone = False         # an undo has put another object in its place

    start_time = property(lambda self: self.alive()._start)
    end_time = property(lambda self: self.alive()._end)
    length = property(lambda self: self._end - self._start)

    def alive(self):
        if self.gone:
            raise RuntimeError("Live has no such clip any more")
        return self

    def _unit(self):
        """Beats in one step of the loop: a second if there is no Warp."""
        return BEATS_A_SECOND if self.is_audio_clip and not self._v["warping"] else 1.0

    def _set(self, key, value):
        self.alive()
        self._track.changed()
        v, n = self._v, self._end - self._start
        if key == "looping" and v["looping"] and not value:   # without loop, the loop is what shows
            v["loop_start"] = v["start_marker"]
            v["loop_end"] = v["start_marker"] + n / self._unit()
        if key == "loop_end" and value <= v["loop_start"] or key == "loop_start" and value >= v["loop_end"]:
            raise RuntimeError("Invalid loop")
        v[key] = value
        if v["looping"]:
            if key == "looping":
                v["end_marker"] = v["loop_end"]
        elif key in ("loop_start", "loop_end"):
            if key == "loop_start":
                v["start_marker"] = value
            nexts = [c._start for c in self._track.arrangement_clips if c._start >= self._end]
            self._end = min([self._start + (v["loop_end"] - v["loop_start"]) * self._unit()] + nexts)

    def cut_left(self, to):
        """The clip starts later: what is heard after that stays the same."""
        v, at = self._v, self._v["start_marker"] + (to - self._start) / self._unit()
        if v["looping"] and at >= v["loop_end"]:
            at = v["loop_start"] + (at - v["loop_start"]) % (v["loop_end"] - v["loop_start"])
        v["start_marker"], self._start = at, to
        if not v["looping"]:
            v["loop_start"] = at

    def cut_right(self, to):
        self._end = to
        if not self._v["looping"]:
            self._v["loop_end"] = self._v["loop_start"] + (to - self._start) / self._unit()

    def clear_all_envelopes(self):
        self.alive()
        self._track.changed()
        self.has_envelopes = False

    def to(self, track, start):
        c = copy.copy(self)
        c._v = dict(self._v)
        c.gone = False
        c._track, c._start = track, float(start)
        c._end = float(start) + (self._end - self._start)
        return c


for _key in ("looping", "loop_start", "loop_end", "start_marker", "end_marker", "warping", "muted", "name", "color"):
    setattr(ArrClip, _key, property(lambda self, k=_key: self.alive()._v[k], lambda self, value, k=_key: self._set(k, value)))


class ArrTrack(object):
    def __init__(self, name, midi=True, group=False):
        self.name, self.color, self.song = name, 0xFF0000, None
        self.has_midi_input, self.has_audio_input = midi, not midi
        self.is_foldable, self.group_track = group, None
        self.is_frozen = self.arm = False
        self.clip_slots = []
        self._clips = []
        self.left = []          # ends of automation without a clip

    @property
    def arrangement_clips(self):
        if self.is_foldable:
            raise RuntimeError("Group tracks have no arrangement clips")
        if self.song:
            self.song.asked += len(self._clips)
        return tuple(self._clips)

    def changed(self):
        if self.song:
            self.song.changed()

    def put(self, start, end, name=""):
        """For the tests: a clip that was there before."""
        self._clips.append(ArrClip(self, start, end, self.has_midi_input, name))
        self._clips.sort(key=lambda c: c._start)
        return self

    def _lay(self, clip):
        if self.is_foldable or self.is_frozen:
            raise RuntimeError("Not on this track")
        if clip.is_midi_clip != self.has_midi_input:
            raise RuntimeError("Clip and track are of different kinds")
        a, b = clip._start, clip._end
        if not 0.0 <= a <= LAST_BEAT:
            raise RuntimeError("Outside the song")
        left = []
        for c in self._clips:
            if c._end <= a or c._start >= b:
                left.append(c)
                continue
            if c._end > b:
                right = c.to(self, c._start)
                right.cut_left(b)
                left.append(right)
            if c._start < a:
                c.cut_right(a)
                left.append(c)
        self._clips = sorted(left + [clip], key=lambda c: c._start)
        if self.song and not self.song.is_playing:
            self.song._jump = [a, JUMP]      # start_time stays
        return clip

    def create_midi_clip(self, start, length):
        self.changed()
        if not self.has_midi_input:
            raise RuntimeError("Not a MIDI track")
        return self._lay(ArrClip(self, start, start + length))

    def duplicate_clip_to_arrangement(self, clip, time):
        clip.alive()
        self.changed()
        new = clip.to(self, time)
        if clip.is_audio_clip and not clip.warping and time >= 30000:
            new._end = new._start + (new._end - new._start) * self.song.stretch
        return self._lay(new)

    def delete_clip(self, clip):
        clip.alive()
        self.changed()
        if clip not in self._clips or self.song and self.song.stuck and clip._start >= 30000:
            raise RuntimeError("The clip belongs to another track")
        self._clips.remove(clip)
        if clip.has_envelopes:
            self.left.append(clip._end)


class Cue(object):
    def __init__(self, time, name):
        self.time, self.name = time, name


class Slot(object):
    def __init__(self, clip=None):
        self.clip = clip

    has_clip = property(lambda self: self.clip is not None)


class ArrSong(object):
    def __init__(self, tracks):
        self.tracks = tracks
        for t in tracks:
            t.song = self
        self.cue_points = []
        self._time = self.start_time = 0.0
        self._jump = None
        self.is_playing = self.record_mode = False
        self.signature_numerator = self.signature_denominator = 4
        self.tempo = 120.0
        self.stretch = 1.0        # tempo far behind the song, against the tempo in it
        self.loop, self.loop_start, self.loop_length = False, 0.0, 4.0
        self.punch_in = self.punch_out = False
        self.stuck = False        # pieces far behind the song cannot be deleted
        self.calls = 0            # changes made
        self.fail_after = None    # this call fails, those behind it work again
        self.begins = self.ends = 0
        self._open = self._loose = False
        self._past = []
        self._ahead = []          # what redo brings back
        self.asked = 0            # how often somebody read the clips of a track
        self._tick = None         # how it was before this tick, if loose changes went on in it

    @property
    def current_song_time(self):
        return self._time

    @current_song_time.setter
    def current_song_time(self, beat):
        if beat != self._time:
            self._jump = [beat, JUMP]
            self.start_time = beat

    def stand(self, beat, start=None):
        """For the tests: the song stands here now."""
        self._time, self._jump, self.start_time = beat, None, beat if start is None else start

    @property
    def last_event_time(self):
        ends = [c._end for t in self.tracks for c in t._clips] + [e for t in self.tracks for e in t.left]
        return max(ends + [self._time, self.loop_start + self.loop_length])

    def _now(self):
        return ([(t, [c.to(t, c._start) for c in t._clips], list(t.left)) for t in self.tracks],
                [(c.time, c.name) for c in self.cue_points])

    def changed(self):
        self.calls += 1
        self._ahead = []
        if self.calls == self.fail_after:
            raise RuntimeError("Live said no")
        if self._open == "empty" or not self._open and not self._loose:
            self._past.append(self._now())
        elif self._loose and self._tick is None:
            self._tick = self._now()
        self._loose = not self._open
        self._open = self._open and "used"

    def begin_undo_step(self):
        self.begins += 1
        if self._tick is not None:
            self._past.append(self._tick)
            self._tick = None
        self._open, self._loose = "empty", False

    def end_undo_step(self):
        self.ends += 1
        self._open = False

    def next_tick(self):
        self._open, self._tick = False, None
        if self._jump:
            self._jump[1] -= 1
            if not self._jump[1]:
                self._time, self._jump = self._jump[0], None

    can_undo = property(lambda self: bool(self._past))
    can_redo = property(lambda self: bool(self._ahead))

    def undo(self):
        self._ahead.append(self._now())
        self._back_to(self._past.pop())

    def redo(self):
        self._past.append(self._now())
        self._back_to(self._ahead.pop())

    def _back_to(self, then):
        self._loose, self._tick = False, None
        clips, cues = then
        for t in self.tracks:
            for c in t._clips:
                c.gone = True
        self.tracks = [t for t, _, _ in clips]
        for t, old, left in clips:
            t._clips, t.left = [c.to(t, c._start) for c in old], list(left)
        self.cue_points = [Cue(a, n) for a, n in cues]

    def foreign(self, change=None):
        """For the tests: somebody else changes something, and it is a step of its own."""
        self.begin_undo_step()
        self.changed()
        if change:
            change()
        self.end_undo_step()

    def set_or_delete_cue(self):
        self.changed()
        at = int(self.current_song_time * 4 + 0.5) / 4      # seen on a Push: always on a 1/16, a half goes up
        kept = [c for c in self.cue_points if c.time != at]
        if len(kept) == len(self.cue_points):
            kept.append(Cue(at, str(len(kept) + 1)))
        self.cue_points = sorted(kept, key=lambda c: c.time)
