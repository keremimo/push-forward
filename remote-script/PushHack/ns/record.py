# record: a new clip in an empty slot, with a length or until it is said again; in a slot with a clip, overdub.
#
# Live records whole bars at least and makes the loop that long. So a shorter length starts on the next beat,
# not on the next bar, and the loop gets its length when the recording has ended.

from .common import bad, id_of, parent_of, safe, slot_of, to_float
from .hold import hold, records

MAX_LENGTH = 1024.0
BAR, BEAT = 4, 7                      # Song.clip_trigger_quantization
QUANTUM = {0: 0.0, 5: 2.0, 7: 1.0, 9: 0.5, 11: 0.25, 13: 0.125}      # in beats
BARS = {1: 8, 2: 4, 3: 2, 4: 1}
GIVE_UP = 20                          # ticks


def _launch(song, length):
    """The launch quantization with which Live records `length` beats. None: that of the Set."""
    bar = 4.0 * song.signature_numerator / song.signature_denominator
    if length % bar:
        return BEAT if not length % 1 else 0
    q = song.clip_trigger_quantization
    beats = BARS[q] * bar if q in BARS else QUANTUM.get(q)
    if beats is None or (beats and length % beats):
        return BAR
    return None


def _overdub_on(song, slot):
    """Live's switch is for all armed tracks. One without a clip that plays would record a new one: the track
    selected on the Push is armed too, so not that one for this moment. One that records stays: its recording ends
    with the arm, and it gets no new one. An arm of the user stays too."""
    track = parent_of(slot)
    hold.begins(song, slot, slot.clip)
    others = [(t, safe(lambda: t.arm, False)) for t in song.tracks if t != track and not hold.is_of_the_user(t)
              and (safe(lambda: t.arm, False) or safe(lambda: t.implicit_arm, False)) and not records(t)]
    for t, armed in others:
        t.implicit_arm = False
        if armed:
            t.arm = False
    try:
        song.session_record = True
    finally:
        for t, armed in others:
            if armed:
                t.arm = True
            t.implicit_arm = True


def _end(song, slot):
    """As Push does it. Live's overdub is on while a new clip records: to start the clip ends the recording, but its notes
    go into the clip still. Overdub off ends both, but on all tracks: not while another one records."""
    if safe(lambda: song.session_record, False) and not any(records(t) for t in song.tracks if t != parent_of(slot)):
        song.session_record = False
    else:
        slot.fire()


def _tired(wait, slot):
    """Nothing plays and nothing is about to: the user stopped it."""
    wait[-1] = 0 if slot.is_triggered else wait[-1] + 1
    return wait[-1] > GIVE_UP


class Record(object):
    def __init__(self):
        self._waits = []              # [slot, length, the clip that we saw recording, ticks without one]
        self._starts = []             # [slot, its clip, ticks]: overdubs when it plays. One at most

    def record(self, song, msg):
        """{track, scene, length, only_empty, only_end}. Answers what it does: record, end, overdub or stop."""
        slot, length = slot_of(song, msg), to_float(msg.get("length", 0))
        if not 0 <= length <= MAX_LENGTH:
            raise bad("bad_arg")
        if slot.has_clip and msg.get("only_empty"):
            raise bad("slot_taken")
        if slot.has_clip:
            if msg.get("only_end") and not slot.clip.is_recording:
                return {"does": "end"}    # it did by itself
            return {"does": self._overdub(song, slot)}
        self._waits = [w for w in self._waits if w[0] != slot]
        t = parent_of(slot)
        if not (safe(lambda: t.arm, False) or safe(lambda: t.implicit_arm, False)):
            raise bad("not_armed")    # Live would only stop the track
        hold.begins(song, slot)
        if not length:
            slot.fire()
            return {"does": "record"}
        q = _launch(song, length)
        slot.fire(**dict({"record_length": length}, **({} if q is None else {"launch_quantization": q})))
        self._waits.append([slot, length, None, 0])
        return {"does": "record"}

    def _overdub(self, song, slot):
        c = slot.clip
        if c.is_recording and not c.is_overdubbing:
            _end(song, slot)
            return "end"
        if not c.is_midi_clip:
            raise bad("wrong_clip_kind")
        if c.is_overdubbing or any(s[0] == slot for s in self._starts):
            self._starts = []
            song.session_record = False
            return "stop"
        if c.is_playing:
            _overdub_on(song, slot)
        else:
            slot.fire()
            self._starts = [[slot, c, 0]]
        return "overdub"

    def _started(self, song, start):
        slot, clip, _ = start
        if id_of(slot) is None or not slot.has_clip or slot.clip != clip:
            return True
        if slot.clip.is_playing:
            _overdub_on(song, slot)
            return True
        return _tired(start, slot)

    def _done(self, wait):
        slot, length, seen, _ = wait
        if id_of(slot) is None:
            return True
        c = slot.clip if slot.has_clip else None
        if seen is not None and c != seen:
            return True                # deleted, or another clip is there
        if c is not None and c.is_recording:
            wait[2] = c
            return False
        if seen is None:
            return _tired(wait, slot)
        if c.loop_end - c.loop_start > length:
            c.loop_end = c.loop_start + length
            c.end_marker = c.loop_end
        return True

    def tick(self, song):
        if self._starts:
            self._starts = [s for s in self._starts if not safe(lambda: self._started(song, s), True)]
        if self._waits:
            self._waits = [w for w in self._waits if not safe(lambda: self._done(w), True)]


def register(reg):
    r = Record()
    reg.command("session", "record", r.record)
    reg.on_tick(r.tick)
