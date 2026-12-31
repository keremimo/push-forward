# A small fake of Live's object model, enough for the namespace tests. What it does and what it refuses was seen on a
# Push with Live 13.0b32.
#
# Undo: Live joins all changes of a script into one step, until begin_undo_step + end_undo_step part them. LOG has the
# changes of the last LomSong, "|" where they were parted. steps() gives them as Undo would take them back.
#
# LomSong.undo takes a step back where the fake says how (clips and routing), and a change after an Undo is a step of its
# own and ends Redo: also a change of an input. OPEN counts begins without an end: Base looks that none is left.
#
# An object that is deleted has the number 0 from then on, also when Undo brings it back: that is a new object.
import copy
import itertools
import sys
import types

from fakes import FakeSong

PTR = itertools.count(1000)    # Live's own number of an object
LOG = []
WORLD = []                     # the last LomSong
OPEN = [0]


def did(what, back=None, again=None):
    LOG.append(what)
    changed(back, again)


def changed(back=None, again=None):
    """A change that Undo knows. LOG does not have it."""
    if WORLD:
        WORLD[-1].history.change(back, again)


class History(object):
    def __init__(self):
        self.done, self.undone, self.parted = [], [], True

    def change(self, back, again):
        if self.parted or not self.done:
            self.done.append([])
        self.done[-1].append((back or (lambda: None), again or (lambda: None)))
        self.undone, self.parted = [], False

    def undo(self):
        if self.done:
            self.undone.append(self.done.pop())
            for back, _ in reversed(self.undone[-1]):
                back()
        self.parted = True

    def redo(self):
        if self.undone:
            self.done.append(self.undone.pop())
            for _, again in self.done[-1]:
                again()
        self.parted = True


def steps():
    out = [[]]
    for x in LOG:
        if x == "|":
            out.append([])
        else:
            out[-1].append(x)
    return [x for x in out if x]


def _held():
    """(object, what holds it) of all that is in the song."""
    song = WORLD[-1]
    todo = [(t, song) for t in list(song.tracks) + list(song.return_tracks) + [song.master_track]]
    todo += [(s, song) for s in song.scenes]
    while todo:
        x, up = todo.pop()
        yield x, up
        for name in ("clip_slots", "devices", "chains", "return_chains", "parameters"):
            todo += [(y, x) for y in getattr(x, name, ())]
        clip = getattr(x, "clip", None)
        if clip is not None:
            todo.append((clip, x))


class Obj(object):
    """All in Live has a number and is held by something."""

    _up = Ellipsis             # a test can say it

    @property
    def canonical_parent(self):
        if self._up is not Ellipsis:
            return self._up
        for x, up in _held():
            if x is self:
                return up
        raise RuntimeError("deleted")

    @canonical_parent.setter
    def canonical_parent(self, up):
        self._up = up


def gone(x):
    x._live_ptr = 0
    for name in ("devices", "chains", "return_chains", "parameters"):
        for y in getattr(x, name, ()):
            gone(y)


class Param(Obj):
    def __init__(self, name, value=0.0, lo=0.0, hi=1.0, quantized=False, items=None):
        self.name, self._value, self.min, self.max = name, value, lo, hi
        self._live_ptr = next(PTR)
        self._default = value
        self.is_quantized = quantized
        self.value_items = items or []
        self.automation_state = 0
        self.is_enabled = True

    @property
    def value(self):
        return self._value

    @value.setter
    def value(self, v):
        if not self.min <= v <= self.max:
            raise RuntimeError("out of range")
        self._value = v
        did("%s=%.2f" % (self.name, v))

    @property
    def default_value(self):
        if self.is_quantized:
            raise RuntimeError("no default for a quantized parameter")
        return self._default

    def str_for_value(self, v):
        return "%.2f" % v


class Mixer(object):
    def __init__(self, sends=2):
        self.volume = Param("Volume", 0.85)
        self.panning = Param("Pan", 0.0, -1.0, 1.0)
        self.sends = [Param("Send %d" % i, 0.0) for i in range(sends)]
        self.track_activator = Param("Track Activator", 1.0)


def _only(kind, name, start):
    """A setting that only an audio (or a MIDI) clip has."""
    key = "_" + name

    def get(self):
        if self.is_midi_clip != (kind == "midi"):
            raise RuntimeError("%s is only available for %s clips" % (name, kind))
        return getattr(self, key, start)

    def set_(self, v):
        get(self)
        if name == "gain" and not 0.0 <= v <= 1.0:
            raise IndexError("Gain is out of range")
        setattr(self, key, v)
        did(name)
    return property(get, set_)


class Clip(Obj):
    def __init__(self, name="Clip", midi=True, length=4.0):
        self.name, self.color, self.length = name, 0x112233, length
        self._live_ptr = next(PTR)
        self.is_midi_clip = midi
        self.is_audio_clip = not midi
        self.looping, self.muted = True, False
        self._times = {"loop_start": 0.0, "loop_end": length, "start_marker": 0.0, "end_marker": length}
        self.is_playing = self.is_triggered = self.is_recording = self.is_overdubbing = False
        self.playing_position = 0.0
        self.signature_numerator = self.signature_denominator = 4
        self.launch_mode = self._launch_quantization = 0
        self.legato = False
        self.velocity_amount = 0.0
        self.gain_display_string = "-6 dB"
        self.file_path = "/x/a.wav"
        self.envelopes = []          # parameters
        self.notes = []
        self._next_note = 1
        self.calls = []

    gain = _only("audio", "gain", 0.5)
    pitch_coarse = _only("audio", "pitch_coarse", 0)
    pitch_fine = _only("audio", "pitch_fine", 0)
    warping = _only("audio", "warping", True)
    warp_mode = _only("audio", "warp_mode", 0)

    def _time(low, high, is_low):
        name = low if is_low else high

        def set_(self, v):
            lo, hi = (v, self._times[high]) if is_low else (self._times[low], v)
            if lo >= hi:
                raise RuntimeError("Cannot set %s there" % name)
            self._times[name] = v
            did(name)
        return property(lambda self: self._times[name], set_)
    loop_start = _time("loop_start", "loop_end", True)
    loop_end = _time("loop_start", "loop_end", False)
    start_marker = _time("start_marker", "end_marker", True)
    end_marker = _time("start_marker", "end_marker", False)
    del _time

    @property
    def launch_quantization(self):
        return self._launch_quantization

    @launch_quantization.setter
    def launch_quantization(self, v):
        if not 0 <= v <= 14:
            raise ValueError("Invalid launch quantization")
        self._launch_quantization = v
        did("launch_quantization")

    @property
    def has_envelopes(self):
        return bool(self.envelopes)

    def clear_envelope(self, param):
        if param in self.envelopes:
            self.envelopes.remove(param)
            did("clear_envelope")

    def clear_all_envelopes(self):
        self.envelopes = []
        did("clear_all_envelopes")

    def fire(self): self.calls.append("fire"); self.is_triggered = True
    def stop(self): self.calls.append("stop")
    def crop(self): self.calls.append("crop"); did("crop")

    def duplicate_loop(self):
        if not self.is_midi_clip:
            raise RuntimeError("Duplicate loop is only available for Midi clips")
        self.calls.append("duplicate_loop"); did("duplicate_loop")

    def quantize(self, grid, amount): self.calls.append(("quantize", grid, amount)); did("quantize")

    def quantize_pitch(self, pitch, grid, amount):
        self._midi()
        self.calls.append(("quantize_pitch", pitch, grid, amount)); did("quantize")

    def _midi(self):
        if not self.is_midi_clip:
            raise RuntimeError("Notes are only available in MIDI Note Clips")

    # notes come out as copies: only apply_note_modifications changes the clip
    def get_notes_extended(self, pitch, span, t, tspan):
        self._midi()
        return [copy.copy(n) for n in self.notes if pitch <= n.pitch < pitch + span and t <= n.start_time < t + tspan]

    def get_all_notes_extended(self):
        self._midi()
        return [copy.copy(n) for n in self.notes]

    def _known(self, ids):
        if not set(ids) <= set(n.note_id for n in self.notes):
            raise ValueError("All given IDs must be present in clip")

    def get_notes_by_id(self, ids):
        self._known(ids)
        return [copy.copy(n) for n in self.notes if n.note_id in ids]

    def remove_notes_by_id(self, ids):
        self._known(ids)
        self.notes = [n for n in self.notes if n.note_id not in ids]
        did("remove_notes")

    def remove_notes_extended(self, pitch, span, t, tspan):
        ids = [n.note_id for n in self.get_notes_extended(pitch, span, t, tspan)]
        self.notes = [n for n in self.notes if n.note_id not in ids]
        did("remove_notes")

    def add_new_notes(self, specs):
        self._midi()
        out = []
        self._next_note = max([self._next_note] + [n.note_id + 1 for n in self.notes])
        for x in specs:
            if not 0 <= x.pitch <= 127:
                raise IndexError("Invalid note pitch")
            n = Note(self._next_note, x.pitch, x.start_time, x.duration, x.velocity)
            n.mute, n.probability = x.mute, x.probability
            self._next_note += 1
            self.notes.append(n)
            out.append(n.note_id)
        did("add_notes")
        return out

    def apply_note_modifications(self, notes):
        self._known([n.note_id for n in notes])
        new = {n.note_id: copy.copy(n) for n in notes}
        self.notes = [new.get(n.note_id, n) for n in self.notes]
        did("change_notes")

    def duplicate_region(self, start, length, to, pitch=-1, by=0):
        self._midi()
        part = [n for n in self.notes if start <= n.start_time < start + length and pitch in (-1, n.pitch)]
        self.add_new_notes([Spec(n.pitch + by, n.start_time - start + to, n.duration, n.velocity) for n in part])


class Spec(object):
    """Live.Clip.MidiNoteSpecification"""

    def __init__(self, pitch, start_time, duration, velocity=100.0, mute=False, probability=1.0, velocity_deviation=0.0,
                 release_velocity=64.0):
        self.velocity_deviation, self.release_velocity = velocity_deviation, release_velocity
        self.pitch, self.start_time, self.duration = pitch, start_time, duration
        self.velocity, self.mute, self.probability = velocity, mute, probability


class Note(object):
    def __init__(self, i, pitch, start, dur=0.25, vel=100.0):
        self.note_id, self.pitch, self.start_time, self.duration = i, pitch, start, dur
        self.velocity, self.mute, self.probability = vel, False, 1.0
        self.velocity_deviation, self.release_velocity = 0.0, 64.0


class Slot(Obj):
    def __init__(self, clip=None):
        self.clip = clip
        self._live_ptr = next(PTR)
        self.is_playing = self.is_triggered = False
        self.has_stop_button = True
        self.is_group_slot = False
        self.calls = []

    @property
    def has_clip(self):
        return self.clip is not None

    def fire(self, record_length=None, launch_quantization=None):
        self.calls.append("fire" if record_length is None else ("fire", record_length, launch_quantization))

    def stop(self): self.calls.append("stop")

    def _put(self, clip):
        if self.clip is not None:
            gone(self.clip)
        self.clip = clip
        if clip is not None:
            clip._live_ptr = next(PTR)

    def create_clip(self, length):
        new = Clip("new", True, length)
        self._put(new)
        did("create_clip", lambda: self._put(None), lambda: self._put(new))

    def delete_clip(self):
        old = self.clip
        self._put(None)
        did("delete_clip", lambda: self._put(old), lambda: self._put(None))

    def duplicate_clip_to(self, other):
        a, b = self.canonical_parent, other.canonical_parent
        if self.clip is None or self.is_group_slot or other.is_group_slot or a.has_midi_input != b.has_midi_input:
            raise RuntimeError("cannot copy there")
        if other.clip is not None:
            gone(other.clip)
        new = copy.copy(self.clip)
        new._live_ptr = next(PTR)
        new.notes, new.envelopes, new.calls = list(new.notes), list(new.envelopes), []
        new._times = dict(new._times)
        other.clip = new
        did("copy_clip")


class Scene(Obj):
    def __init__(self, name):
        self.name, self.color, self.is_triggered, self.tempo = name, 0, False, 0.0
        self._live_ptr = next(PTR)
        self.calls = []

    def fire(self): self.calls.append("fire")
    def fire_as_selected(self): self.calls.append("fire_as_selected")


class Device(Obj):
    def __init__(self, name, params=None, chains=None, drum_pads=None, plugin=None):
        self.name, self.class_name, self.type, self.is_active = name, name, 1, True
        self._live_ptr = next(PTR)
        self.class_display_name = name
        if plugin:
            self.class_name, self.class_display_name = "PluginDevice", plugin
        self.parameters = params or [Param("Device On", 1.0, 0.0, 1.0, True, ["Off", "On"]),
                                     Param("Gain", 0.5), Param("Mode", 1.0, 0.0, 3.0, True, ["a", "b", "c", "d"])]
        self.chains = chains or []
        self.return_chains = []
        self.visible_macro_count = 8 if chains else 0
        self.can_have_drum_pads = drum_pads is not None
        self.can_have_chains = bool(chains) or self.can_have_drum_pads
        self.drum_pads = drum_pads or []
        self.view = type("V", (), {"is_collapsed": False, "selected_drum_pad": None})()

    def copy_pad(self, a, b):
        src, dst = [next(p for p in self.drum_pads if p.note == n) for n in (a, b)]
        if not src.chains:
            raise RuntimeError("Cannot copy empty drum pad!")
        dst.chains, dst.name = [Chain(src.name)], src.name
        did("copy_pad")


class Holder(Obj):
    """A track or a chain: has devices."""

    def delete_device(self, i):
        gone(self.devices[i])
        del self.devices[i]
        did("delete_device")


class ChainMixer(object):
    def __init__(self):
        self.volume, self.panning = Param("Chain Volume", 0.85), Param("Chain Pan", 0.0, -1.0, 1.0)
        self.sends = []


class Chain(Holder):
    def __init__(self, name, devices=None):
        self.name, self.color, self.mute, self.solo = name, 5, False, False
        self._live_ptr = next(PTR)
        self.mixer_device = ChainMixer()
        self.devices = devices or []


class Pad(object):
    def __init__(self, note, name="Pad"):
        self.note, self.name, self.mute, self.solo, self.chains = note, name, False, False, [object()]

    def delete_all_chains(self):
        self.chains = []
        did("delete_all_chains")


class Name(object):
    def __init__(self, display_name):
        self.display_name = display_name


class Routing(object):
    """Routing as Live has it: the channels offered depend on the type."""

    def __init__(self, options):
        self._options = options                # {type name: [channel names]}
        self._type = Name(next(iter(options)))
        self._chan = Name(options[self._type.display_name][0]) if options[self._type.display_name] else Name("")

    @property
    def types(self):
        return [Name(n) for n in self._options]

    @property
    def channels(self):
        return [Name(n) for n in self._options[self._type.display_name]]

    def _set(self, kind, chan):
        self._type, self._chan = kind, chan

    def _change(self, kind, chan):
        old = self._type, self._chan
        self._set(kind, chan)
        if (old[0].display_name, old[1].display_name) != (kind.display_name, chan.display_name):
            changed(lambda: self._set(*old), lambda: self._set(kind, chan))

    def set_type(self, rt):
        assert rt.display_name in self._options
        ch = self._options[rt.display_name]
        self._change(Name(rt.display_name), Name(ch[0] if ch else ""))

    def set_channel(self, rc):
        assert rc.display_name in self._options[self._type.display_name]
        self._change(self._type, Name(rc.display_name))


def audio_in():
    return {"Ext. In": ["1", "2", "1/2", "3/4"], "Resampling": [], "No Input": []}


def midi_in():
    return {"All Ins": ["All Channels", "Ch. 1"], "Computer Keyboard": ["All Channels"],
            "Push 2 Out": ["All Channels", "Ch. 1"], "FromPush": ["All Channels"], "No Input": []}


def outs():
    return {"Main": ["Track In"], "Ext. Out": ["1/2", "3/4"], "Sends Only": []}


class Track(Holder):
    def __init__(self, name, midi=True, slots=3):
        self.name, self.color = name, 0xFF0000
        self.has_midi_input, self.has_audio_input = midi, not midi
        self.is_foldable = False
        self.fold_state = 0
        self.group_track = None
        self.mute = self.solo = self._arm = self._implicit_arm = False
        self.can_be_armed = True
        self.is_frozen = False
        self._live_ptr = next(PTR)
        self.data = {}
        self.is_visible = True
        self.current_monitoring_state = 1
        self.mixer_device = Mixer()
        self.clip_slots = [Slot() for _ in range(slots)]
        self.devices = []
        self.playing_slot_index = self.fired_slot_index = -1
        self.output_meter_left = self.output_meter_right = 0.0
        self._in = Routing(midi_in() if midi else audio_in())
        self._out = Routing(outs())
        self.view = type("V", (), {"selected_device": None, "device_insert_mode": 0})()
        self.calls = []

    def _set_arm(self, on):
        self._arm = on
        WORLD[-1].push_soon = True
        WORLD[-1].unheard()

    def _set_implicit_arm(self, on):
        self._implicit_arm = on
        WORLD[-1].unheard()

    arm = property(lambda self: self._arm, _set_arm)
    implicit_arm = property(lambda self: self._implicit_arm, _set_implicit_arm)

    def stop_all_clips(self): self.calls.append("stop_all_clips")

    def duplicate_clip_slot(self, i):
        """Into the next free slot. Makes a scene if there is none."""
        song = WORLD[-1]
        n = next((k for k in range(i + 1, len(self.clip_slots)) if not self.clip_slots[k].has_clip), None)
        if n is None:
            song.create_scene(-1)
            n = len(self.clip_slots) - 1
        self.clip_slots[i].duplicate_clip_to(self.clip_slots[n])
        return n

    def get_data(self, key, default): return self.data.get(key, default)
    def set_data(self, key, value): self.data[key] = value

    available_input_routing_types = property(lambda self: self._in.types)
    available_input_routing_channels = property(lambda self: self._in.channels)

    def _set_input(self, v):
        if self.raw is not None:
            self.raw.ended = True
        self._in.set_type(v)

    raw = None          # the Song, until Live had a moment for a track that is new
    input_routing_type = property(lambda self: self._in._type, _set_input)
    input_routing_channel = property(lambda self: self._in._chan, lambda self, v: self._in.set_channel(v))
    available_output_routing_types = property(lambda self: self._out.types)
    available_output_routing_channels = property(lambda self: self._out.channels)
    output_routing_type = property(lambda self: self._out._type, lambda self, v: self._out.set_type(v))
    output_routing_channel = property(lambda self: self._out._chan, lambda self, v: self._out.set_channel(v))


class MasterTrack(Holder):
    def __init__(self):
        self.name, self.color = "Master", 0
        self._live_ptr = next(PTR)
        self.mixer_device = Mixer(0)
        self.devices = []
        self.output_meter_left = self.output_meter_right = 0.0
        self._out = Routing({"Ext. Out": ["1/2", "3/4"]})
        self.mute = self.solo = False
        self.view = type("V", (), {"selected_device": None, "device_insert_mode": 0})()


MasterTrack.available_output_routing_types = property(lambda self: self._out.types)
MasterTrack.available_output_routing_channels = property(lambda self: self._out.channels)
MasterTrack.output_routing_type = property(lambda self: self._out._type, lambda self, v: self._out.set_type(v))
MasterTrack.output_routing_channel = property(lambda self: self._out._chan, lambda self, v: self._out.set_channel(v))


class View(object):
    def __init__(self, song):
        self._song, self._track = song, song.tracks[0]
        self.selected_scene = song.scenes[0]
        self.detail_clip = None
        self.highlighted_clip_slot = None
        self.follow_song = True
        self.draw_mode = False
        self.selected = []
        self.soon = None       # Live selects a loaded device some ms later, unless one is selected after the load

    def _select(self, t):
        self._track = t
        self._song.push_arms()

    selected_track = property(lambda self: self._track, _select)

    def later(self):
        if self.soon is not None:
            self.select_device(self.soon)

    def select_device(self, dev):
        self.selected.append(dev)
        self.soon = None
        up = dev
        while not isinstance(up, (Track, MasterTrack)):
            up = up.canonical_parent
            if up is WORLD[-1]:
                return
        self.selected_track = up
        up.view.selected_device = dev


class LomSong(FakeSong):
    def __init__(self):
        FakeSong.__init__(self)
        del LOG[:]
        WORLD[:] = []
        self.history = History()
        self._can = {}
        self.tracks = [Track("Bass"), Track("Keys"), Track("Audio", midi=False)]
        self.return_tracks = [Track("A Reverb")]
        self.master_track = MasterTrack()
        self.scenes = [Scene("Intro"), Scene("Verse"), Scene("Chorus")]
        self.view = View(self)
        self.metronome = self.record_mode = self._recording = False
        self.arrangement_overdub = False
        self.is_counting_in = False
        self.can_jump_to_next_cue = self.can_jump_to_prev_cue = False
        self.can_capture_midi = False
        self.groove_amount = self.swing_amount = 0.0
        self.root_note, self.scale_name, self.scale_mode = 0, "Major", False
        self.scale_intervals = [0, 2, 4, 5, 7, 9, 11]
        self.session_automation_record = self.re_enable_automation_enabled = False
        self.midi_recording_quantization = 0
        self.clip_trigger_quantization = 4       # one bar
        self.calls = []
        WORLD[:] = [self]

    push = False         # Push's script runs too

    def _automatic(self, t):
        return bool(getattr(t, "has_midi_input", False)) and hasattr(t, "clip_slots") \
            and t.input_routing_type.display_name.startswith(("All Ins", "FromPush"))

    def _must_restore(self):
        """Live's option Exclusive Arm is on. "Press [Note] to arm the track" is on the screen."""
        sel = self.view.selected_track
        return self._automatic(sel) and not sel.arm and any(t.arm for t in self.tracks)

    def push_arms(self):
        """Its rule, each time something is selected: only the selected track, and none while another one is armed."""
        self.push_soon = False
        if self.push:
            on = not self._must_restore()
            for t in self.tracks:
                t.implicit_arm = on and t is self.view.selected_track and self._automatic(t)

    push_soon = False    # after a change of arm it does that some 10 ms later

    def push_note(self):
        """A press of Note on the Push."""
        if self.push and self._must_restore():
            for t in self.tracks:
                t.arm = False
            self.push_arms()

    def push_track(self, t):
        """A press of a track button on the Push, in the mode of notes. In the mode of clips it only selects."""
        self.view.selected_track = t
        self.push_note()

    def unheard(self):
        """Live ends a recording at once when its track is not armed any more."""
        if not self.push:
            return
        for t in self.tracks:
            if t.arm or t.implicit_arm:
                continue
            for s in t.clip_slots:
                if s.has_clip and s.clip.is_recording:
                    s.clip.is_recording = s.clip.is_overdubbing = self._recording = False
                elif not s.has_clip:
                    s.is_triggered = False
            t.fired_slot_index = -1

    # a test can say it
    can_undo = property(lambda self: self._can.get("undo", bool(self.history.done)), lambda self, v: self._can.update(undo=v))
    can_redo = property(lambda self: self._can.get("redo", bool(self.history.undone)), lambda self, v: self._can.update(redo=v))

    def _record(self, on):
        """Overdub in each armed track with a clip that plays, else a new clip in the scene that is selected."""
        self._recording = on
        for t in self.tracks:
            clips = [s.clip for s in getattr(t, "clip_slots", []) if s.has_clip and s.clip.is_playing]
            if on and not (t.arm or t.implicit_arm):
                continue
            for c in clips:
                c.is_overdubbing = c.is_recording = on
            i = self.scenes.index(self.view.selected_scene)
            if on and not clips and i < len(t.clip_slots) and not t.clip_slots[i].has_clip:
                t.clip_slots[i].clip = Clip("recorded")

    session_record = property(lambda self: self._recording, _record)

    count_in_duration = property(lambda self: 1)      # Live has no setter for it

    def begin_undo_step(self):
        LOG.append("|")
        OPEN[0] += 1
        self.history.parted = True

    def end_undo_step(self): OPEN[0] -= 1
    def re_enable_automation(self): self.re_enable_automation_enabled = False
    def stop_all_clips(self): self.calls.append("stop_all_clips")
    def capture_and_insert_scene(self): self.calls.append("capture"); self.scenes.append(Scene("Captured"))

    # Live selects what it makes
    def _make(self, kind, i):
        t = Track({"midi": "MIDI", "audio": "Audio"}[kind], midi=kind == "midi", slots=len(self.tracks[0].clip_slots))
        self.tracks.insert(len(self.tracks) if i == -1 else i, t)
        self.view.selected_track = t
        t.raw = self
        did("create_track")
        return t

    ended = False

    def breathe(self):
        """Live's own work between two turns of ours. Seen on a Push, Live 13.0b32: another input for a track that is
        1 ms old ends Live a moment later. 16 ms are enough."""
        for t in self.tracks:
            t.raw = None

    def create_midi_track(self, i=-1): return self._make("midi", i)
    def create_audio_track(self, i=-1): return self._make("audio", i)

    def create_return_track(self):
        self.return_tracks.append(Track("B"))
        self.view.selected_track = self.return_tracks[-1]
        did("create_track")
        return self.return_tracks[-1]

    def create_scene(self, i):
        i = len(self.scenes) if i == -1 else i
        self.scenes.insert(i, Scene("New"))
        for t in self.tracks:
            t.clip_slots.insert(i, Slot())
        self.view.selected_scene = self.scenes[i]
        did("create_scene")
        return self.scenes[i]

    def duplicate_scene(self, i):
        self.calls.append(("dup_scene", i))
        self.create_scene(i + 1)

    def delete_scene(self, i):
        gone(self.scenes[i])
        del self.scenes[i]
        did("delete_scene")

    def move_device(self, dev, dest, pos):
        """0 is before the first, len(devices) behind the last."""
        self.calls.append(("move", dev.name, pos))
        up = dev.canonical_parent
        if getattr(dev, "stuck", False):
            raise RuntimeError("Couldn't move device.")
        i = up.devices.index(dev)
        dest.devices.insert(pos, dev)
        del up.devices[i + 1 if up is dest and pos <= i else i]
        did("move_device")
        return pos

    def undo(self):
        self.calls.append("undo")
        self.history.undo()

    def redo(self):
        self.calls.append("redo")
        self.history.redo()

    def tap_tempo(self): self.calls.append("tap")
    def continue_playing(self): self.calls.append("continue")


# ---- the module Live ----
class Item(object):
    """In Live's browser. `what`: effect, instrument, sample, late (a plugin that comes some ticks later)."""

    def __init__(self, name, children=(), what=None, folder=False):
        self.name, self._children, self.what = name, list(children), what
        self.is_loadable, self.is_folder = what is not None, folder
        self.is_device = what is not None and "." not in name
        self.opened = 0
        self.uri = "query:" + name

    def at(self, uri):
        """The address, and those of all below, as Live has them: query:AudioFx#Echo:FileId_1."""
        self.uri = uri
        for c in self._children:
            c.at(uri + (":" if "#" in uri else "#") + c.name.replace(" ", "%20"))
        return self

    @property
    def children(self):
        self.opened += 1
        return list(self._children)

    @property
    def iter_children(self):
        self.opened += 1
        return iter(self._children)


class Browser(object):
    def __init__(self, song):
        self.song, self.previewed, self.late = song, [], []
        self.sounds = Item("Sounds", [Item("Bass", [Item("Wobble.adg", what="instrument"), Item("Warm.adv", what="preset")], folder=True)])
        self.audio_effects = Item("Audio Effects", [Item("Echo", [Item("Far.adv", what="effect")], what="effect"),
                                                    Item("Amp", what="effect"), Item("Late", what="late")])
        self.samples = Item("Samples", [Item("s%d.wav" % i, what="sample") for i in range(250)])
        self.plugins = Item("Plug-Ins", [Item("Maker", [Item("Reverb X", what="late")], folder=True)])
        self.plugins.children[0].children[0].is_device = False      # so says Live
        self.user_folders = [Item("My Folder", folder=True)]
        self.colors = []
        self.sounds.at("query:Sounds"), self.audio_effects.at("query:AudioFx"), self.samples.at("query:Samples")
        self.plugins.at("query:Plugins")

    def load_item(self, item):
        """An instrument takes the place of the one that is there. A preset goes into the instrument it is for. A MIDI
        effect goes before the instrument, an effect never does. Whatever is selected."""
        song, t = self.song, self.song.view.selected_track
        dev = Device(item.name.split(".")[0])
        dev.type = {"effect": 2, "midi": 4}.get(item.what, 1)
        did("load")
        if item.what == "late":
            self.late.append((t, dev))
            return
        if item.what == "instrument" and not getattr(t, "has_midi_input", False):
            t = song.create_midi_track(-1)       # Live makes a track that fits
        sel = t.view.selected_device
        pad = getattr(getattr(sel, "view", None), "selected_drum_pad", None)
        if item.what == "sample" and pad is not None:
            old = pad.chains[0] if pad.chains else None
            inside = getattr(old, "devices", [])
            if inside and inside[0].class_name == "OriginalSimpler":     # it gets another sample
                inside[0].name = dev.name
                return
            if inside and inside[0].chains:                              # a rack on the pad stays, with the sound in it
                inside[0].chains[0].devices[:] = [dev]
                song.view.soon = dev
                return
            new = Chain(dev.name, [dev])
            sel.chains[:] = [c for c in sel.chains if c is not old] + [new]
            if not getattr(pad, "is_behind", False):
                pad.chains, pad.name = [new], dev.name
            song.view.soon = dev
            return
        if item.what == "sample" and not getattr(t, "has_midi_input", False):
            t.clip_slots[song.scenes.index(song.view.selected_scene)].clip = Clip(dev.name, midi=False)
            return                               # over what was there
        up = sel.canonical_parent if sel is not None else t
        synth = next((d for d in up.devices if d.type == 1), None)
        first = up.devices.index(synth) if synth is not None else -1
        if item.what == "preset":                # Live keeps the device
            synth.name = dev.name
            return
        at = up.devices.index(sel) + 1 if sel is not None else len(up.devices)
        if t.view.device_insert_mode == 1:
            at -= 1
        elif t.view.device_insert_mode == 0 and sel is not None:
            up, at = t, len(t.devices)
        if item.what == "instrument" and synth is not None:
            gone(synth)
            up.devices[first] = dev
        else:
            if item.what == "midi":
                at = min(at, max(first, 0))
            elif item.what == "effect":
                at = max(at, first + 1)
            up.devices.insert(at, dev)
        song.view.select_device(dev)
        song.view.soon = dev

    def arrive(self):
        for t, dev in self.late:
            t.devices.append(dev)
            t.view.selected_device = dev
        self.late = []

    def preview_item(self, item): self.previewed.append(item.name)
    def stop_preview(self): self.previewed.append(None)


class Conversions(object):
    """harmony, melody and drums come seconds later, right behind the track of the clip and with a clip in its scene.
    The others come at once."""

    AudioToMidiType = types.SimpleNamespace(harmony_to_midi="harmony", melody_to_midi="melody", drums_to_midi="drums")

    def __init__(self):
        self.pending = []

    def is_convertible_to_midi(self, song, clip): return True

    def audio_to_midi_clip(self, song, clip, kind):
        self.pending.append(clip.canonical_parent)

    def arrive(self, song):
        for slot in self.pending:
            source = slot.canonical_parent
            t = song.create_midi_track(song.tracks.index(source) + 1)
            t.clip_slots[source.clip_slots.index(slot)].clip = Clip("to MIDI")
        self.pending = []

    def create_midi_track_with_simpler(self, song, clip): song.create_midi_track(-1)
    def create_drum_rack_from_audio_clip(self, song, clip): song.create_midi_track(-1)
    def create_midi_track_from_drum_pad(self, song, pad): song.create_midi_track(-1)
    def sliced_simpler_to_drum_rack(self, song, simpler): did("to_drum_rack")


def live(song):
    """A module Live for this song. Put it into sys.modules["Live"]."""
    app = types.SimpleNamespace(browser=Browser(song))
    return types.SimpleNamespace(
        Clip=types.SimpleNamespace(MidiNoteSpecification=Spec), Conversions=Conversions(),
        Track=types.SimpleNamespace(DeviceInsertMode=types.SimpleNamespace(default=0, selected_left=1, selected_right=2)),
        Application=types.SimpleNamespace(get_application=lambda: app))


def with_live(case):
    """For this test there is a Live. Its browser: Live.Application.get_application().browser."""
    mod = live(case.song)
    sys.modules["Live"] = mod
    case.addCleanup(sys.modules.pop, "Live", None)
    return mod
