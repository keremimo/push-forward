# keep: what is selected on the Push comes back after something that Live does only with the selection. Loading acts
# on the selected track, and Live selects each track and scene that it makes.

import time

from .common import all_tracks, id_of, safe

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
    """For a track that Live makes some seconds after we asked: it is selected then."""

    def __init__(self):
        self._held = None

    def wait(self, song, held):
        self._held, self._song, self._until = held, song, clock() + LATE
        self._tracks = set(id_of(t) for t in all_tracks(song))

    def tick(self, song):
        if self._held is None:
            return
        if song != self._song or clock() > self._until:
            self._held = None
        elif len(all_tracks(song)) > len(self._tracks):
            # another one is selected: somebody picked it meanwhile
            if id_of(song.view.selected_track) not in self._tracks:
                self._held.back(song)
            self._held = None
        else:
            self._held = Held(song)       # what the user picks meanwhile comes back


late = Late()


def register(reg):
    reg.on_tick(late.tick)
