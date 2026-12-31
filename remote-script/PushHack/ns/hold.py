# hold: a real arm on the track of play while it records.
#
# play's implicit_arm is not enough for that: Push's script takes it off each time something is selected, and a track
# that has neither arm for a moment has lost its recording, also if one comes back at once. Seen on a Push.
#
# But an armed track that is not the selected one wakes a rule of Push's script (Live's option Exclusive Arm is on):
# it takes implicit_arm off all tracks, so the pads of the Push are silent and what it records ends, and Note takes
# arm off all, so what we record ends. So the track that is selected on the Push gets an arm of ours too, before ours.
# The same when an add-on arms a track (track.set): the user did that on another surface, and the Push shall go on.
# Add-ons do not hear of the arm that the Push's track has from us.
#
# One way to lose the recording is left, and we cannot help it: the button of another MIDI track, in the mode of notes.
# Push's script takes arm off all tracks and selects in one go. It means to: with one Push that ends a recording too.
#
# This goes on until the recording has ended, also when the add-on is gone. Our arms are marked in the Set: one that was
# saved meanwhile loses them when it is opened.

from .common import id_of, parent_of, safe

MARK = "pushhack.arm"
KEEP = 3                # ticks. Between "about to" and "records" Live can say neither
SWEEP = 50


def _is_marked(t):
    return bool(safe(lambda: t.get_data(MARK, None)))


def _put(t):
    """False: somebody else has armed it."""
    if t.arm and not _is_marked(t):
        return False
    safe(lambda: t.set_data(MARK, True))           # first: Live can end between the two
    if not t.arm:
        t.arm = True
    return True


def _forget(t):
    safe(lambda: t.set_data(MARK, None))


def records(t):
    return any(safe(lambda: s.clip.is_recording, False) for s in safe(lambda: t.clip_slots, ()) if s.has_clip)


class _Recording(object):
    def __init__(self, track):
        self.track, self.ours = track, False
        self.slot = None        # it was told to record
        self.overdub = None     # the clip, if we started that
        self.idle = 0

    def arm(self):
        self.ours = self.ours or _put(self.track)

    def let_go(self):
        """The arm is somebody else's from now on, or off."""
        if self.ours:
            self.ours = False
            _forget(self.track)

    def runs(self):
        """It records, or is about to."""
        slots, fired, playing = self.track.clip_slots, self.track.fired_slot_index, self.track.playing_slot_index
        if 0 <= fired < len(slots) and not slots[fired].has_clip:
            return True
        if id_of(self.slot) is not None and not self.slot.has_clip and self.slot.is_triggered:
            return True
        c = slots[playing].clip if 0 <= playing < len(slots) else None
        if c is None:
            return False
        return bool(c.is_overdubbing and c == self.overdub if c.is_overdubbing else c.is_recording)


class Hold(object):
    def __init__(self):
        self.played = lambda: None         # the track of play
        self.forget()

    def forget(self):
        self._all = []
        self._lent = None                  # the track of the Push that has an arm from us
        self._asked = []                   # armed by an add-on, for the user
        self._ticks = 0

    def _of(self, t):
        return next((x for x in self._all if x.track == t), None)

    def _add(self, t):
        x = _Recording(t)
        self._all.append(x)
        return x

    def begins(self, song, slot, overdub=None):
        """Before Live is told to record."""
        t = parent_of(slot)
        if t != self.played():
            return
        x = self._of(t) or self._add(t)
        x.slot, x.overdub, x.idle = slot, overdub, 0
        self._arm(song, x)

    def _arm(self, song, x):
        if not x.track.arm or _is_marked(x.track):
            self._beside(song, x.track)
        x.arm()

    def look(self, song):
        """A recording on the track of play that somebody else began."""
        t = self.played()
        if t is not None and id_of(t) is not None and self._of(t) is None and _Recording(t).runs():
            self._arm(song, self._add(t))

    def by_a_client(self, song, t, on):
        """track.set sets arm: it is the user's from now on."""
        if not on:
            t.arm = False
        x = self._of(t)
        if x is not None:
            x.let_go()
        if t == self._lent:
            _forget(t)
        self._asked = [a for a in self._asked if a != t] + ([t] if on else [])
        self._beside(song)                 # before the arm, as for a recording
        if on:
            t.arm = True

    def is_armed(self, t):
        """For add-ons: without the arm that the track of the Push has from us."""
        return bool(safe(lambda: t.arm, False)) and not (t == self._lent and _is_marked(t))

    def is_of_the_user(self, t):
        """Somebody else than we has armed it."""
        return safe(lambda: t.arm, False) and not _is_marked(t)

    def _beside(self, song, coming=None):
        """The track that is selected on the Push gets an arm too. Not while the user has one armed."""
        ours = [x.track for x in self._all if x.ours or x.track == coming] + self._asked
        old, sel = self._lent, song.view.selected_track
        new = sel if ours and sel not in ours and safe(lambda: sel.has_midi_input, False) \
            and safe(lambda: sel.can_be_armed, False) and not any(self.is_of_the_user(t) and t not in ours for t in song.tracks) else None
        if new == old:
            return                         # also if the user took it off
        self._lent = new
        if new is not None:
            safe(lambda: _put(new))        # before the old one goes: never a moment with only ours
        if old is not None and old not in ours and _is_marked(old):
            if old == sel:
                old.implicit_arm = True    # it can record
            if old.arm:
                old.arm = False
            _forget(old)

    def _end(self, x):
        self._all.remove(x)
        if x.ours:
            x.track.arm = False
            x.let_go()
            if x.track == self.played():       # Push's script took it off with that
                x.track.implicit_arm = True

    def tick(self, song):
        self.look(song)
        for x in list(self._all):
            if id_of(x.track) is None:
                self._all.remove(x)
                continue
            if x.ours and not x.track.arm:
                x.let_go()
            x.idle = 0 if x.runs() else x.idle + 1
            if x.idle > KEEP:
                self._end(x)
        if self._lent is not None and _is_marked(self._lent) and not safe(lambda: self._lent.arm, True):
            _forget(self._lent)            # the next one to arm it is the user
        self._asked = [t for t in self._asked if id_of(t) is not None and safe(lambda: t.arm, False)]
        self._beside(song)
        self._ticks += 1
        if not self._ticks % SWEEP:
            self._sweep(song)

    def _sweep(self, song):
        for t in song.tracks:
            x = self._of(t)
            if not (x and x.ours) and t != self._lent and _is_marked(t):
                safe(lambda: setattr(t, "arm", False))
                _forget(t)


hold = Hold()


def register(reg):
    hold.forget()
    reg.on_new_set(hold.forget)
    reg.on_tick(hold.tick)
