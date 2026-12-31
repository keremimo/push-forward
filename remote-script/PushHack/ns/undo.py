# undo: where one step of Live's Undo ends and the next begins.
#
# Live joins all that a script changes into one step, however long it takes, until begin_undo_step and end_undo_step
# part them. So we part before each edit, and once before a turn of a knob: the values that follow join it.
#
# Not parted is worse than one Undo too many. An edit that is joined with a recording before it (record a clip,
# delete it) ends Live at the Undo: "AManeuver::UnDo: Unknown receiver". Seen on a Push, Live 13.0b32.
#
# Joined on purpose: what one client does to one clip in a moment. An add-on that writes a pattern again takes all notes
# out and puts the new ones in, and after one Undo the clip must not be empty. A slower one says "turn".
#
# Live parts at the next begin all of the same tick from what was before. So a turn is not closed in the
# tick of its last value, else that value is a step of its own.

import time

from .common import clip_of, id_of, parent_of, safe, slot_of

clock = time.monotonic

QUIET = 1.0        # seconds without a value: the turn is over
AT_ONCE = 0.2      # values of two knobs closer than this: turned together, one step. Edits of one clip too
SAME_TICK = 0.02

# each one is a step of its own
EDITS = {
    "session": ("create_clip", "delete_clip", "capture_scene", "create_scene", "duplicate_scene", "delete_scene",
                "copy_clip", "duplicate_clip", "new", "record"),
    "clip": ("quantize", "crop", "duplicate_loop", "add_notes", "remove_notes", "convert", "edit_notes", "copy_notes",
             "double", "transpose", "clear_automation"),
    "device": ("delete", "move", "set_active", "reset_param"),
    "track": ("create", "reset", "ensure", "set_routing"),
    "listen": ("on",),
    "notes": ("pad_to_track", "slices_to_drum_rack", "set_simpler", "copy_drum_pad", "clear_drum_pad"),
    "browser": ("load", "load_sample", "load_uri", "load_plugin", "load_on"),
    "transport": ("capture_midi",),
}
# settings that can be dragged: a turn, also when the client does not say so
VALUES = {
    "clip": ("set",), "device": ("set_chain",), "session": ("set_scene",), "notes": ("set_drum_pad", "set_scale"),
}
# of one client, on one clip, AT_ONCE: one step
WRITES = {"session": ("create_clip",), "clip": ("add_notes", "remove_notes", "edit_notes", "set")}
# change nothing that Undo takes back, or are said while a knob turns: the turn goes on
CALM_NS = ("own", "undo", "modes", "meters", "debug", "listen", "play", "transport")
CALM = {
    "track": ("list", "get", "routing", "select", "stop"),
    "session": ("get", "fire_clip", "stop_clip", "fire_scene", "stop_all", "select_scene", "select_clip_slot"),
    "device": ("list", "params", "select", "selected", "plugins", "chains"),
    "clip": ("get", "fire", "stop", "notes", "convert_options"),
    "notes": ("scale", "drum_pads", "slices", "select_drum_pad"),
    "browser": ("list_plugins", "dump", "open", "preview", "preview_stop"),
    "arrangement": ("snapshot", "position", "select_clip"),
}
MIX = ("volume", "pan", "send")

REFS = ("track", "scene", "device", "path", "index", "chain", "note",
        "device_id", "param_id", "clip_id", "chain_id")
NO_KEY = ("id", "ns", "cmd", "turn", "value", "norm")


def _key(ns, cmd, msg):
    """What is turned: two values with the same key belong together."""
    send = msg.get("send")
    return (ns, cmd, tuple((k, str(msg[k])) for k in REFS if k in msg),
            tuple(sorted(k for k in msg if k not in REFS and k not in NO_KEY)),
            str(send.get("index")) if isinstance(send, dict) else "")


def _is_plain_value(ns, cmd, msg):
    """Without "turn" a value does what it did before there were turns: it joins what is there."""
    if msg.get("turn") is True:
        return False
    return (ns, cmd) == ("device", "set_param") or \
        (ns, cmd) == ("track", "set") and set(msg) - {"id", "ns", "cmd", "track", "turn"} <= set(MIX)


def _place(song, msg):
    """The number of the slot, or of a clip in the arrangement."""
    if "clip_id" not in msg and msg.get("detail"):
        clip = clip_of(song, msg)
        slot = parent_of(clip)
        return id_of(slot if hasattr(slot, "has_clip") else clip)
    return id_of(slot_of(song, msg))


def _records(song, msg):
    return bool(safe(lambda: song.session_record) or safe(lambda: song.record_mode)
                or safe(lambda: clip_of(song, msg).is_recording))


def _ends_recording(song, ns, cmd, msg):
    """The end belongs to the recording. A step between them is a press of Undo that does nothing, seen on a Push."""
    return (ns, cmd) == ("session", "record") and bool(safe(lambda: slot_of(song, msg).clip.is_recording))


def _is_turn(ns, cmd, msg):
    if msg.get("turn") is True or cmd in VALUES.get(ns, ()):
        return True
    return (ns, cmd) == ("track", "set") and not any(k in msg for k in MIX)


class Undo(object):
    def __init__(self, busy):
        self._busy = busy         # an edit of the arrangement runs: it has a step of its own open
        self._keys = set()        # what is turned now. Empty: no turn
        self._last = 0.0          # the time of the last value
        self._written = None      # (client, place, time) of the last edit, if it was one of WRITES
        self._ending = False

    def _part(self, song):
        self._keys, self._ending = set(), False
        if not self._busy() and hasattr(song, "begin_undo_step"):
            song.begin_undo_step()
            song.end_undo_step()

    def part(self, song):
        """What comes next is a step of its own. False: not now."""
        if self._keys or self._busy():
            return False
        self._part(song)
        self._written = None
        return True

    def forget(self):
        self._keys, self._ending, self._written = set(), False, None

    def before(self, song, ns, cmd, msg, client):
        """The hub calls this before each command."""
        if _is_plain_value(ns, cmd, msg):
            return
        now, writes, joins = clock(), None, False
        if cmd in WRITES.get(ns, ()) and not _records(song, msg):
            writes = (client, safe(lambda: _place(song, msg)), now)
            joins = self._written is not None and writes[1] is not None and self._written[:2] == writes[:2] \
                and now - self._written[2] <= AT_ONCE and not self._ending
        if _is_turn(ns, cmd, msg):
            key = _key(ns, cmd, msg)
            goes_on = self._keys and not self._ending and now - self._last <= QUIET \
                and (key in self._keys or now - self._last <= AT_ONCE)
            if not (goes_on or joins):
                self._part(song)
            self._keys.add(key)
            self._last = now
        elif joins:
            self._last = now
        elif cmd in EDITS.get(ns, ()) and (self._keys or not _ends_recording(song, ns, cmd, msg)):
            self._part(song)
        elif (ns, cmd) in (("transport", "undo"), ("transport", "redo")):
            self._keys = set()
        elif ns in CALM_NS or cmd in CALM.get(ns, ()):
            return
        elif self._keys:
            self._part(song)
        self._written = writes

    def end(self, song, msg):
        self._ending, self._written = bool(self._keys), None

    def tick(self, song):
        if self._keys and clock() - self._last > (SAME_TICK if self._ending else QUIET):
            self._part(song)


def register(reg):
    u = Undo(lambda: reg.busy())
    reg.before = lambda song, ns, cmd, msg, client: safe(lambda: u.before(song, ns, cmd, msg, client))
    reg.part = u.part
    reg.on_new_set(u.forget)
    reg.command("undo", "end", u.end)
    reg.on_tick(u.tick)
