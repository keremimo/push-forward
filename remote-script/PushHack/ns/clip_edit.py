# clip_edit: the notes and the automation of one clip. Everything is checked before the first change, and
# each command is one step of Undo.

from ..errors import CommandError
from .common import bad, clamp, clip_of, not_recording, param_of, safe, to_float, to_int

MAX_NOTES = 2000
SHORTEST = 0.001        # beats. Live takes a note without length, and nobody can see it


def _midi_clip(song, msg):
    c = clip_of(song, msg)
    if not safe(lambda: c.is_midi_clip, False):
        raise bad("wrong_clip_kind")
    return c


def _between(lo, hi, conv=to_float):
    def fn(v):
        v = conv(v)
        if not lo <= v <= hi:
            raise bad("bad_arg")
        return v
    return fn


# what a client says -> (Live's name, the check)
FIELDS = {
    "pitch": ("pitch", _between(0, 127, to_int)),
    "start": ("start_time", to_float),
    "length": ("duration", _between(SHORTEST, 100000)),
    "velocity": ("velocity", lambda v: clamp(to_float(v), 1.0, 127.0)),
    "mute": ("mute", bool),
    "chance": ("probability", lambda v: clamp(to_float(v), 0.0, 1.0)),
}


def _list(msg, key):
    items = msg.get(key, [])
    if not isinstance(items, list) or len(items) > MAX_NOTES:
        raise bad("bad_arg")
    return items


def _fields(item):
    if not isinstance(item, dict):
        raise bad("bad_arg")
    return {live: check(item[k]) for k, (live, check) in FIELDS.items() if k in item}


def _spec_class():
    import Live
    return Live.Clip.MidiNoteSpecification


def _by_number(c, ids):
    try:
        return c.get_notes_by_id(ids) if ids else []
    except ValueError:             # Live: "All given IDs must be present in clip"
        have = set(int(n.note_id) for n in c.get_all_notes_extended())
        raise CommandError("bad_note", {"ids": [i for i in ids if i not in have]})


# all that a note has
NOTE = ("pitch", "start_time", "duration", "velocity", "mute", "probability", "velocity_deviation", "release_velocity")


def _as_it_was(c, was):
    """Writes the notes of `was` back: {number: what it has}. One that is gone comes with a new number."""
    there = set(int(n.note_id) for n in c.get_all_notes_extended())
    if there - set(was):
        c.remove_notes_by_id(sorted(there - set(was)))
    gone = [v for i, v in was.items() if i not in there]
    if gone:
        c.add_new_notes(tuple(_spec_class()(**v) for v in gone))
    stay = sorted(there & set(was))
    if stay:
        notes = c.get_notes_by_id(stay)
        for n in notes:
            for name, v in was[int(n.note_id)].items():
                setattr(n, name, v)
        c.apply_note_modifications(notes)


def edit_notes(song, msg):
    """{add, change, remove}: all or nothing."""
    c = _midi_clip(song, msg)
    add = [dict({"duration": 0.25, "velocity": 100.0}, **_fields(x)) for x in _list(msg, "add")]
    if not all("pitch" in x and "start_time" in x for x in add):
        raise bad("bad_arg")
    change = {to_int(x.get("id") if isinstance(x, dict) else None): _fields(x) for x in _list(msg, "change")}
    remove = [to_int(i) for i in _list(msg, "remove")]
    if not all(change.values()) or set(change) & set(remove):
        raise bad("bad_arg")
    if not (add or change or remove):
        raise bad("no_changes")
    notes = _by_number(c, list(change))
    _by_number(c, remove)
    for n in notes:
        for name, v in change[int(n.note_id)].items():
            setattr(n, name, v)
    specs = tuple(_spec_class()(**x) for x in add)
    was, added = None, []
    if bool(change) + bool(remove) + bool(specs) > 1:       # each of the three is done as a whole or not at all
        was = {int(n.note_id): {k: getattr(n, k) for k in NOTE if hasattr(n, k)} for n in c.get_all_notes_extended()}
    try:
        if change:
            c.apply_note_modifications(notes)
        if remove:
            c.remove_notes_by_id(remove)
        if specs:
            added = [int(i) for i in c.add_new_notes(specs)]
    except Exception:
        if was is not None:
            _as_it_was(c, was)           # not song.undo(): that takes back all of a turn, or what somebody else did
        raise
    return {"added": added}


def copy_notes(song, msg):
    """The notes that start in from..to, once more at `at`. `pitch`: only those."""
    c = not_recording(_midi_clip(song, msg))
    lo, hi, at = to_float(msg.get("from")), to_float(msg.get("to")), to_float(msg.get("at"))
    pitch = FIELDS["pitch"][1](msg["pitch"]) if msg.get("pitch") is not None else -1
    if hi <= lo:
        raise bad("bad_arg")
    c.duplicate_region(lo, hi - lo, at, pitch)


def double(song, msg):
    """The loop twice as long, with its notes twice. Without a loop: from start to end."""
    not_recording(_midi_clip(song, msg)).duplicate_loop()


def transpose(song, msg):
    """All notes, or those of `pitches`, by so many semitones. An audio clip: its pitch."""
    c, by = clip_of(song, msg), to_int(msg.get("by"))
    if not c.is_midi_clip:
        c.pitch_coarse = clamp(int(c.pitch_coarse) + by, -48, 48)
        return
    only = [to_int(p) for p in _list(msg, "pitches")] if "pitches" in msg else None
    notes = c.get_all_notes_extended()
    if only is not None:
        notes = c.get_notes_by_id([n.note_id for n in notes if n.pitch in only])
    if not all(0 <= n.pitch + by <= 127 for n in notes):
        raise bad("bad_arg")
    for n in notes:
        n.pitch += by
    if len(notes):
        c.apply_note_modifications(notes)


def clear_automation(song, msg):
    c = clip_of(song, msg)
    if "param_id" in msg:
        c.clear_envelope(param_of(song, msg))
    else:
        c.clear_all_envelopes()


def _not_busy(reg, fn):
    def call(song, msg):
        if reg.busy():
            raise bad("busy")
        return fn(song, msg)
    return call


def register(reg):
    reg.command("clip", "edit_notes", _not_busy(reg, edit_notes))
    reg.command("clip", "copy_notes", copy_notes)
    reg.command("clip", "double", double)
    reg.command("clip", "transpose", transpose)
    reg.command("clip", "clear_automation", clear_automation)
