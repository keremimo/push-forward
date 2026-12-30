# hold: a real arm on the track of play while it records.
#
# play's implicit_arm is not enough for that: Push's script takes it off each time something is selected, and Live ends
# the recording at once, before our next tick. Seen on a Push: the clip was cut. With `arm` the recording goes on.
#
# But while a track is armed, Push's script gives implicit_arm to none, and the pads of the Push are silent. So as long
# as the arm is ours, we give it to the track that is selected there.
#
# This goes on until the recording has ended, also when the add-on is gone. The arm is marked in the Set: one that was
# saved meanwhile loses it when it is opened.

from .common import id_of, parent_of, safe

MARK = "pushhack.arm"
KEEP = 3                # ticks. Between "about to" and "records" Live can say neither
SWEEP = 50


class _Recording(object):
    def __init__(self, track):
        self.track, self.ours = track, False
        self.slot = None        # it was told to record
        self.overdub = None     # the clip, if we started that
        self.idle = 0

    def arm(self):
        if not self.track.arm:
            safe(lambda: self.track.set_data(MARK, True))      # first: Live can end between the two
            self.track.arm = self.ours = True

    def let_go(self):
        """The arm is somebody else's from now on, or off."""
        if self.ours:
            self.ours = False
            safe(lambda: self.track.set_data(MARK, None))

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
        self._lent = None                  # the track of the Push that has implicit_arm from us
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
        x.arm()
        self._beside(song)

    def look(self, song):
        """A recording on the track of play that somebody else began."""
        t = self.played()
        if t is not None and id_of(t) is not None and self._of(t) is None and _Recording(t).runs():
            self._add(t).arm()
            self._beside(song)

    def by_a_client(self, t):
        """track.set has set arm: it is the user's now."""
        x = self._of(t)
        if x is not None:
            x.let_go()

    def _beside(self, song):
        """Push's rule, as if our arm were not there."""
        ours = [x.track for x in self._all if x.ours]
        if not ours:
            self._lent = None
            return
        sel = song.view.selected_track
        free = safe(lambda: sel.has_midi_input, False) \
            and not any(safe(lambda: t.arm, False) and t not in ours for t in song.tracks)
        old, self._lent = self._lent, sel if free else None
        if old is not None and old != self._lent and old != self.played():
            safe(lambda: setattr(old, "implicit_arm", False))
        if free and not sel.implicit_arm:
            sel.implicit_arm = True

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
        self._beside(song)
        self._ticks += 1
        if not self._ticks % SWEEP:
            self._sweep(song)

    def _sweep(self, song):
        for t in song.tracks:
            x = self._of(t)
            if not (x and x.ours) and safe(lambda: t.get_data(MARK, None)):
                safe(lambda: setattr(t, "arm", False))
                safe(lambda: t.set_data(MARK, None))


hold = Hold()


def register(reg):
    hold.forget()
    reg.on_new_set(hold.forget)
    reg.on_tick(hold.tick)
