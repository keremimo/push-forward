# usage: how full Live is. Its own numbers: the load meter of Live on a computer, and what each track costs.

from ..errors import CommandError
from .common import id_of, safe
from .track import ref_of

MOST = 3        # heaviest tracks


def app():
    import Live
    return Live.Application.get_application()


def _impact(track):
    n = safe(lambda: float(track.performance_impact), 0.0)
    return n if n > 0 else 0.0      # also for nan


def usage(song):
    try:
        live = app()
        average, peak = float(live.average_process_usage), float(live.peak_process_usage)
    except Exception:
        raise CommandError("failed")
    tracks = list(song.tracks) + list(song.return_tracks) + [song.master_track]
    costs = sorted(((_impact(t), i) for i, t in enumerate(tracks)), key=lambda c: (-c[0], c[1]))
    return {"average": round(average, 1), "peak": round(peak, 1),
            "tracks": [{"ref": ref_of(song, tracks[i]), "id": id_of(tracks[i]),
                        "name": safe(lambda: tracks[i].name, ""), "impact": round(n, 3)}
                       for n, i in costs[:MOST] if n > 0]}


def register(reg):
    reg.command("usage", "get", lambda song, msg: usage(song))
    reg.topic("usage", usage, every=10)      # once a second
