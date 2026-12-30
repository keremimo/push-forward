# keep: what is selected on the Push comes back after something that Live does only with the selection. Loading acts
# on the selected track, and Live selects each track and scene that it makes.

import time

from .common import id_of, index_of, parent_of, safe

clock = time.monotonic

LATE = 30.0     # seconds: "to MIDI" makes its track so much later at most. 2 s for 8 beats on a Push


class Held(object):
    """The selection, to be put back."""

    def __init__(self, song):
        self.track = song.view.selected_track
        self.scene = safe(lambda: song.view.selected_scene)
        self.device = safe(lambda: self.track.view.selected_device)

    def back(self, song):
        view = song.view
        if self.device is not None and id_of(self.device):
            safe(lambda: view.select_device(self.device))     # selects its track too
        if view.selected_track != self.track:
            safe(lambda: setattr(view, "selected_track", self.track))
        if self.scene is not None and view.selected_scene != self.scene:
            safe(lambda: setattr(view, "selected_scene", self.scene))


class Late(object):
    """For the track that Live makes from a clip some seconds after we asked: it is selected then. Only that one, right
    behind the track of the clip and with a clip in the same scene. A new track of somebody else stays selected."""

    def __init__(self):
        self._held = None

    def wait(self, song, held, slot):
        self._held, self._until = held, clock() + LATE
        self._source = parent_of(slot)
        self._scene = index_of(safe(lambda: list(self._source.clip_slots), []), slot)
        self._tracks = set(id_of(t) for t in song.tracks)

    def _ours(self, song):
        tracks = list(song.tracks)
        i = index_of(tracks, self._source) + 1
        if not 0 < i < len(tracks) or id_of(tracks[i]) in self._tracks:
            return None
        t = tracks[i]
        return t if safe(lambda: t.has_midi_input and t.clip_slots[self._scene].has_clip, False) else None

    def tick(self, song):
        if self._held is None:
            return
        if clock() > self._until:
            self._held = None
            return
        ours = self._ours(song)
        if ours is None:
            self._held = Held(song)       # what the user picks meanwhile comes back
            return
        if song.view.selected_track == ours:
            self._held.back(song)
        self._held = None


late = Late()


def register(reg):
    reg.on_tick(late.tick)
