# A made-up arrangement that behaves as Live 12.4.17 did on a Push: a clip put over another one cuts it,
# start_time cannot be set, loop_end sets the length only while the clip does not loop.
import copy

BEATS_A_SECOND = 2.0      # 120 BPM
LAST_BEAT = 1576800.0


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

    start_time = property(lambda self: self._start)
    end_time = property(lambda self: self._end)
    length = property(lambda self: self._end - self._start)

    def _unit(self):
        """Beats in one step of the loop: a second if there is no Warp."""
        return BEATS_A_SECOND if self.is_audio_clip and not self._v["warping"] else 1.0

    def _set(self, key, value):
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

    def to(self, track, start):
        c = copy.copy(self)
        c._v = dict(self._v)
        c._track, c._start = track, float(start)
        c._end = float(start) + (self._end - self._start)
        return c


for _key in ("looping", "loop_start", "loop_end", "start_marker", "end_marker", "warping", "muted", "name", "color"):
    setattr(ArrClip, _key, property(lambda self, k=_key: self._v[k], lambda self, value, k=_key: self._set(k, value)))


class ArrTrack(object):
    def __init__(self, name, midi=True, group=False):
        self.name, self.color, self.song = name, 0xFF0000, None
        self.has_midi_input, self.has_audio_input = midi, not midi
        self.is_foldable, self.group_track = group, None
        self.is_frozen = self.arm = False
        self.clip_slots = []
        self._clips = []

    @property
    def arrangement_clips(self):
        if self.is_foldable:
            raise RuntimeError("Group tracks have no arrangement clips")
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
        return clip

    def create_midi_clip(self, start, length):
        self.changed()
        if not self.has_midi_input:
            raise RuntimeError("Not a MIDI track")
        return self._lay(ArrClip(self, start, start + length))

    def duplicate_clip_to_arrangement(self, clip, time):
        self.changed()
        return self._lay(clip.to(self, time))

    def delete_clip(self, clip):
        self.changed()
        if clip not in self._clips:
            raise RuntimeError("The clip belongs to another track")
        self._clips.remove(clip)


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
        self.current_song_time, self.is_playing, self.record_mode = 0.0, False, False
        self.signature_numerator = self.signature_denominator = 4
        self.tempo = 120.0
        self.loop, self.loop_start, self.loop_length = False, 0.0, 4.0
        self.punch_in = self.punch_out = False
        self.calls = 0            # changes made
        self.fail_after = None    # this call fails, those behind it work again
        self.steps, self.open = 0, 0
        self._past = []

    def _now(self):
        return [[c.to(t, c._start) for c in t._clips] for t in self.tracks], [(c.time, c.name) for c in self.cue_points]

    def changed(self):
        self.calls += 1
        if self.calls == self.fail_after:
            raise RuntimeError("Live said no")
        if not self.open:
            self._past.append(self._now())

    def begin_undo_step(self):
        self.open += 1
        self._past.append(self._now())

    def end_undo_step(self):
        self.open -= 1
        self.steps += 1

    def undo(self):
        clips, cues = self._past.pop()
        for t, old in zip(self.tracks, clips):
            t._clips = old
        self.cue_points = [Cue(a, n) for a, n in cues]

    def set_or_delete_cue(self):
        self.changed()
        kept = [c for c in self.cue_points if c.time != self.current_song_time]
        if len(kept) == len(self.cue_points):
            kept.append(Cue(self.current_song_time, str(len(kept) + 1)))
        self.cue_points = sorted(kept, key=lambda c: c.time)
