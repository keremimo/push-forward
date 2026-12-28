# arrangement: the Set's arrangement (tracks, clips, locators) and the position,
# for the hacks that show the arrangement. Built from a Song-like object, so tests use a fake.
#
# The snapshot costs time on a big Set, so a Feed rebuilds it at most about once
# a second and waits longer after a slow build (BUILD_BUDGET_TICKS_PER_SEC).
# Loop and punch state are NOT in the snapshot: they live in the position,
# which is cheap and sent when it changes, so a loop toggle or a knob turn
# shows up almost at once.

from ..errors import CommandError
from .arrange_edit import Runner, beats

SNAPSHOT_EVERY_TICKS = 10         # update_display runs ~10x/s -> ~1 build/s
BUILD_BUDGET_TICKS_PER_SEC = 200  # wait (build seconds x 200) ticks: <= ~5% of the time


def _safe(fn, default=None):
    try:
        return fn()
    except Exception:
        return default


def build_snapshot(song):
    all_tracks = list(song.tracks)
    tracks = []
    for t in all_tracks:
        if _safe(lambda: t.is_foldable, False):
            kind = "group"
        elif _safe(lambda: t.has_midi_input, False):
            kind = "midi"
        else:
            kind = "audio"
        group = -1
        g = _safe(lambda: t.group_track)
        if g is not None:
            group = _safe(lambda: all_tracks.index(g), -1)
        clips, muted = [], []
        if kind != "group":
            for c in _safe(lambda: list(t.arrangement_clips), []):
                if _safe(lambda: c.muted, False):
                    muted.append(len(clips))
                clips.append([
                    beats(c.start_time),
                    beats(c.end_time),
                    _safe(lambda: c.name, "") or "",
                    _safe(lambda: int(c.color), 0),
                ])
        tracks.append({
            "name": _safe(lambda: t.name, "") or "",
            "kind": kind,
            "color": _safe(lambda: int(t.color), 0),
            "group": group,
            "clips": clips,
            "muted": muted,       # indexes into clips
            "frozen": bool(_safe(lambda: t.is_frozen, False)),
        })
    locators = []
    for cp in _safe(lambda: list(song.cue_points), []):
        locators.append({"time": beats(cp.time), "name": _safe(lambda: cp.name, "") or ""})
    return {
        "tracks": tracks,
        "locators": locators,
        "sig": [_safe(lambda: int(song.signature_numerator), 4),
                _safe(lambda: int(song.signature_denominator), 4)],
        "tempo": float(_safe(lambda: song.tempo, 120.0)),
    }


def build_position(song):
    return {
        "time": round(float(song.current_song_time), 3),
        "playing": bool(song.is_playing),
        "bta": bool(_safe(lambda: song.back_to_arranger, False)),
        "loop_on": bool(_safe(lambda: song.loop, False)),
        "loop_start": round(float(_safe(lambda: song.loop_start, 0.0)), 4),
        "loop_length": round(float(_safe(lambda: song.loop_length, 4.0)), 4),
        "punch_in": bool(_safe(lambda: song.punch_in, False)),
        "punch_out": bool(_safe(lambda: song.punch_out, False)),
        "record": bool(_safe(lambda: song.record_mode, False)),
    }


class Order(object):
    """A number for the list of tracks: another one after a track came, went or moved, and in another Set."""

    def __init__(self):
        self._tracks, self._n = None, 0

    def __call__(self, song):
        tracks = list(song.tracks)
        if tracks != self._tracks:
            self._tracks, self._n = tracks, self._n + 1
        return self._n


class Feed(object):
    """Rate-limited snapshot shared by every subscriber."""

    def __init__(self, log=None, clock=None, busy=None, build=None):
        import time
        self._busy = busy or (lambda: False)      # an edit runs: its pieces are not the song
        self._log = log or (lambda m: None)
        self._clock = clock or time.time
        self._tick = 0
        self._next = 0
        self._build = build or (lambda song: build_snapshot(song))
        self._cache = None

    def snapshot(self, song):
        self._tick += 1
        if self._cache is None or self._tick >= self._next and not self._busy():
            t0 = self._clock()
            self._cache = self._build(song)
            took = self._clock() - t0
            self._next = self._tick + max(SNAPSHOT_EVERY_TICKS, int(took * BUILD_BUDGET_TICKS_PER_SEC))
            if took > 0.1:
                self._log("PushHack: arrangement snapshot took %.0f ms; next in %d ticks"
                          % (took * 1000, self._next - self._tick))
        return self._cache

    def renew(self):
        """The song changed just now: do not wait."""
        self._cache = None

    def position(self, song):
        return build_position(song)


# ---- commands ----
def back_to_arrangement(song):
    # Same call Push's own script uses: writing 0 triggers it.
    if hasattr(song, "back_to_arranger"):
        song.back_to_arranger = 0
        return
    for t in list(song.tracks):
        try:
            if hasattr(t, "back_to_arranger"):
                t.back_to_arranger = 0
        except Exception:
            pass


def _bta(song, msg):
    back_to_arrangement(song)


def _toggle(attr):
    def fn(song, msg):
        setattr(song, attr, not getattr(song, attr))
    return fn


def _select_clip(song, msg):
    """Select the arrangement clip on a track that starts at `start` (beats):
    the track becomes the selected track and the clip shows in the Detail view.
    Raises bad_track, bad_arg, or no_clip."""
    from .common import track_of, to_float
    track = track_of(song, msg.get("track"))
    start = to_float(msg.get("start"))
    found = None
    for c in _safe(lambda: list(track.arrangement_clips), []):
        if abs(float(c.start_time) - start) < 1e-3:
            found = c
            break
    if found is None:
        raise CommandError("no_clip")
    song.view.selected_track = track
    song.view.detail_clip = found


# The arrangement commands that are not in transport: Back to
# Arrangement and the loop/punch toggles.
def _toggles():
    return {"loop_toggle": _toggle("loop"), "punch_in_toggle": _toggle("punch_in"),
            "punch_out_toggle": _toggle("punch_out")}


def register(reg):
    order = Order()

    def build(song):
        return dict(build_snapshot(song), order=order(song))
    feed = Feed(lambda m: reg.log(m), busy=lambda: runner.busy(), build=build)

    def renew():
        feed.renew()
        reg.renew("arrangement")
    runner = Runner(renew, log=lambda m: reg.log(m), order=order)

    def undo(song):
        runner.undo(song)
        renew()

    def redo(song):
        song.redo()
        renew()
    reg.busy, reg.undo, reg.redo = runner.busy, undo, redo
    reg.command("arrangement", "edit", runner.start)
    reg.topic("edit", runner.state)
    reg.on_tick(runner.tick)
    reg.command("arrangement", "snapshot", lambda song, msg: build(song))
    reg.command("arrangement", "position", lambda song, msg: feed.position(song))
    reg.command("arrangement", "bta", _bta)
    reg.command("arrangement", "select_clip", _select_clip)
    for name, fn in _toggles().items():
        reg.command("arrangement", name, fn)
    reg.topic("arrangement", feed.snapshot)
    reg.topic("position", feed.position)
