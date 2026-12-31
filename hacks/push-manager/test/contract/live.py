"""Stands for Live: the real PushHack Remote Script on its real port and socket, with a made-up Set.
Only in a container: contract_test.sh starts it. Arguments: folder remote-script."""
import os
import sys
import time

if not os.path.exists("/.dockerenv"):
    sys.exit("only in a container")
sys.path[:0] = [sys.argv[1], sys.argv[1] + "/tests"]
from lom import LomSong, Name  # noqa: E402
from test_pushhack_class import StubControlSurface, install_stub  # noqa: E402

install_stub()
song = StubControlSurface.song_obj = LomSong()
song.tempo = 97.5
song.root_note, song.scale_name, song.scale_mode = 9, "Minor", True
song.scale_intervals = [0, 2, 3, 5, 7, 8, 10]
add = song.create_midi_track


def create(i):
    """A new track can be fed by the first one and can feed the port of a hack."""
    was = song.view.selected_track
    add(i)
    song.view.selected_track = was      # Live selects the new one, and the user goes back
    new = song.tracks[-1]
    new._in._options[song.tracks[0].name] = ["Post FX"]
    new._out._options["Contract"] = ["Ch. 1"]


song.create_midi_track = create
Name.attached_object = property(lambda self: next((t for t in song.tracks if t.name == self.display_name), None))

from PushHack import create_instance  # noqa: E402

script = create_instance(None)
print("\n".join(script.logs), flush=True)
while True:  # as Live: some ticks each second
    script.update_display()
    time.sleep(0.02)
