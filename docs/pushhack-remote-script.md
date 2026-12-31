# PushHack Remote Script

PushHack is one Remote Script for every add-on that needs Live. It ships with this software. Add-ons talk
to it over a local socket. It runs each request on Live's engine thread.

Source: `remote-script/PushHack/`. Tests: `make test-remote-script`.

## Set up

Select **PushHack** in a control-surface slot in Live (Preferences, Input and Output: None) and
restart Live. Push Manager's System page shows if it runs.

## Connect

| Where | Address |
|---|---|
| Push, macOS, Linux | Unix socket `/tmp/push-hack.sock` (owner only) |
| Any system | TCP `127.0.0.1:7704` |

One JSON object per line, both ways. A client may keep the connection open (to subscribe) or use
one connection per request.

```
-> {"id":1,"ns":"transport","cmd":"get"}
<- {"id":1,"ok":true,"data":{"playing":false,"tempo":120.0, ...}}
-> {"id":2,"ns":"transport","cmd":"nope"}
<- {"id":2,"ok":false,"error":"unknown_cmd"}
```

- `id` is yours; the reply repeats it. `ns` is the namespace. `cmd` is the command. Other keys are
  the arguments.
- A failed request gets `"ok":false` and a short `error` code. A bad line never drops the client.
- Commands with no `ns` are built in: `hello`, `subscribe`, `unsubscribe`.

### hello

`{"id":1,"cmd":"hello"}` returns `protocol`, `script_version`, `namespaces` and `topics`. Check
`protocol` (now 1) and that the namespaces or topics you need exist.

### subscribe

```
-> {"id":2,"cmd":"subscribe","topics":["tempo","selection"]}
<- {"id":2,"ok":true,"data":{"topics":["selection","tempo"]}}
<- {"t":"event","topic":"tempo","data":{"tempo":120.0}}      (now, and on every change)
```

An event is sent when the value changes. A topic is not recomputed every tick: each has a minimum
interval, and the script waits longer after a slow build, so a big Set costs Live little.

### Old clients

The old Browser Bridge text commands (`ping`, `get_tempo`, `load:...`) and the old arrangement socket
`/tmp/push-hack-arrangement.sock` were removed in script 0.4.0. A client whose first byte is not `{` gets one
line, `{"ok":false,"error":"old_protocol"}`, and the script closes the connection. Use the JSON protocol.

## References

| What | How to name it |
|---|---|
| track | An index into the Set's tracks, `"return:N"`, `"master"`, `"selected"` or `"id:N"` |
| scene | An index, or `"id:N"` |
| clip | `"track"` and `"scene"` (the session slot), or `"clip_id"` alone, or `"detail": true` for the clip in the detail view |
| device | `"track"` and `"device"` (an index), or `"path"`: `[device, chain, device, ...]` to go into racks, or `"device_id"` alone |
| chain, parameter | `"chain_id"`, `"param_id"`, alone (`device.set_chain`, `device.set_param`, `device.reset_param`, `clip.clear_automation`) |

An `id` is Live's own number of a thing. `track.list`, `device.list` and the `own.*` topics give them. It stays when the thing
moves or gets a new name. It ends when Live restarts or another Set opens. An index can mean another track a moment later, an `id`
cannot. If this Live has no such numbers, `id` is missing.

A thing that was deleted and comes back with Undo has a **new** `id`. The old one gives `bad_track`, `bad_scene`, `no_clip`,
`bad_device`, `bad_chain` or `bad_param`.

Volume is the raw mixer value, 0 to 1 (0.85 is 0 dB). Pan is -1 to 1. Parameter values are raw
(between `min` and `max`); `display` is Live's text for the value.

## Error codes

An error reply may carry `data` with detail (for example the valid names for `bad_routing`).

`bad_json`, `old_protocol`, `bad_routing`, `wrong_track_kind`, `no_cmd`, `unknown_ns`, `unknown_cmd`, `unknown_topic`, `failed` (Live refused; see
Live's Log.txt), `bad_arg`, `no_changes`, `bad_track`, `bad_scene`, `bad_device`, `bad_param`,
`param_disabled`, `bad_chain`, `bad_note` (`data.ids`: the notes that are not there), `not_armed`, `gone` (an old item of the browser),
`refused` (Live does not take this value: `data` has `name`, and `changed`, what was set before it), `bad_pad`, `bad_view`, `no_clip`, `slot_taken`, `too_big`, `cannot_arm`,
`wrong_clip_kind`, `not_looping`, `not_a_drum_rack`, `not_a_simpler`, `not_sliced`, `not_found`, `not_loadable`,
`nothing_to_undo`, `nothing_to_redo`, `no_cue`, `nothing_to_capture`, `busy`, `clip_changed`, `bad_target`,
`track_frozen`, `recording`, `not_warped`, `song_too_long`, `too_many`, `playing`.

## Undo

Live puts all changes of a script into one step of Undo, with no time limit. So the script parts them:

- Each command that edits (clips, notes, devices, tracks, scenes, loading) is a step of its own.
- One turn of a knob is one step. Send `"turn": true` with each value of the turn. The turn ends after 1 second without a value,
  with another command that edits, or with `undo.end` (send it when the finger leaves the knob). Two knobs that turn at the same time are one step.
- `"turn": true` works with every command, for example with `clip.transpose` or `clip.edit_notes`.
- The settings in `clip.set`, `device.set_chain`, `session.set_scene`, `notes.set_drum_pad` and `notes.set_scale` are always a turn.
- A value in `device.set_param`, or only `volume`, `pan` or `send` in `track.set`, without `"turn"`: it joins the step before it, as before 0.7.0. It does not end a turn.
- `create_clip`, `add_notes`, `remove_notes`, `edit_notes` and `clip.set` from one add-on, for one clip, less than 0.2 seconds apart, are one step. Not while Live
  records. To delete a clip is always a step of its own.

To write a pattern again, use `clip.edit_notes` (one command), or send `remove_notes` and `add_notes` in one packet: that was one step each time (20 of 20). If you wait for the first answer, Live itself sometimes makes two
steps of them (about 1 of 4, with 10 to 30 ms between them), also with `"turn"`. After one Undo the clip is empty then.

Before 0.7.0, edits of an add-on that came one after the other were one step. If yours belong together, send `"turn": true` with all of them.

Undo in Live can also change which track is selected on the Push.
A recording is two steps in Live most of the time: the notes, then the clip. `session.record` adds none at its end.

When another Set opens, the script forgets all `id`s, turns and what you sent with `own.set`. Send `own.set` again.

## Namespaces

### transport
`get` (playing, tempo, beat, signature, loop, punch, metronome, record, undo state), `play {from}` (`from`: the beat to start at. Without it, Live
starts at its own start mark, not at the play position), `stop`,
`play_toggle`, `continue`, `set_tempo {v}`, `set_time {v}`, `set_loop {start, length}`,
`set_loop_on {on}`, `set_punch_in {on}`, `set_punch_out {on}`,
`set {metronome, record_mode, session_record, overdub, automation, record_quantize, groove_amount, swing}`, `undo`, `redo`,
`restore_automation`, `tap_tempo`, `jump_cue {to: "next"|"prev"}`, `capture_midi`.

`automation`: Live records what you turn into the clips. `automation_overridden`: something was turned by hand, and
`restore_automation` lets the automation play again. `record_quantize`: 0 off, 1 1/4, 2 1/8, 3 1/8T, 4 1/8 and 1/8T, 5 1/16, 6 1/16T, 7 1/16 and
1/16T, 8 1/32. `count_in` (0 none, 1 one bar, 2 two bars, 3 four bars) can only be read: `set {count_in}` answers `refused`.

### track
`list` (tracks, returns, master, selected), `get {track}`, `set {track, name, color, mute, solo, arm,
volume, pan, send: {index, value}, monitoring, fold}`, `select {track}`, `stop {track}`,
`create {kind: "midi"|"audio"|"return", after}` (answers `id` too. With `after`, a track, the selection on the Push comes back),
`reset {track, what: "volume"|"pan"|"send:N"}` (the start value), `routing {track}` (the current input and output type and channel, and the names Live offers), `set_routing {track, input_type, input_channel, output_type, output_channel}`.

Routing is set by display name ("Ext. In", "1/2", "Main"; case does not matter). The type is set before the channel, because the channels Live offers depend on the type. A name Live does not offer fails with `bad_routing`, and `data` has `side`, `what`, `want`, `options` (the valid names) and `changed` (what was already set). Master and return tracks have output only. A channel may be a list of names: the first one Live offers is used (for an add-on that does not know which pair the user enabled).

`ensure {kind: "audio"|"midi", name, <routing keys>, monitoring}` finds the track called `name`, or creates it, and sets its routing and monitoring (monitoring: 0 In, 1 Auto, 2 Off). It returns `{track, created, changed, routing}`. Calling it again does not create a second track. If a track of that name exists but is the other kind, it fails with `wrong_track_kind`. If the routing fails after the track was created, the new track stays and the next call finds it. This changes the user's Set: call it because the user asked for it, not silently on every start.

Live ends if a track gets another input in the moment in which it was made (seen with Live 13.0b32, also in an empty Set). So `ensure`, `set_routing` and `play.take` wait for two ticks when the track is new and an input is to be set: the answer comes about 0.2 seconds later, and the other commands of the same client wait behind it. If another Set is opened meanwhile, the answer is `bad_track`. You do not have to do anything for this. Scripts before 0.7.0 do not wait: there, make the track without an input, and send `set_routing` 0.2 seconds later.

### play
For an add-on with pads of its own, which plays one track beside the Push. `take {track, input, apart}`: the track gets the MIDI port `input`
as its input. It sounds without its Arm button, together with its clips, and an empty slot of it records. The answer has `track`, `id`, `before`
(the input that was there) and `also` (other MIDI tracks that hear the same notes now). `give`: the track gets its old input back.

Call `take` again every 2 seconds while you play. After 5 seconds without it, the script gives the input back, so nothing stays
changed if the add-on ends. Another track in `take` gives back the first one. If the user picks another input in the meantime, it stays.
The old input is also noted in the Set, so that a Set which was saved while you played gets it back when it is opened again.
Live has each change of an input in its Undo, and a change after an Undo ends Redo. So:

- `take` and `give` are no edits for the user. If an Undo takes back only such a change, the script goes one step further: one press of Undo is one edit.
- If an Undo or a Redo selects another track on the Push, the script changes no input for that while Redo is possible. If the user selects a track, it does so at once, and Redo is over.
- If an Undo brings your port back on a track that you gave back, the script takes it out again within 5 seconds. It does so only once while the track is not used, so that the user can go on with Undo.

A Set that was saved while you played has your port in it on that track, and the Push's port on the track that was selected. PushHack puts both back when it opens the Set. A Live without PushHack does not:
the tracks then hear no other keyboard. Set **MIDI From** of both tracks to **All Ins** again (or to what was there before).

If Live ends without saving and recovers the Set, your port can still be on a track, but the note about the old input is gone. So the first `take` in a Set gives **All Ins** to
each other track that has your port and no note. If it finds one (your own track counts too), tracks with the Push's port and no note get **All Ins** too.

A track with the input **All Ins** hears your notes too when it is selected on the Push. So the script gives it the Push's own port as
input as long as it is selected and you play. A keyboard on another MIDI port does not reach that track then. `"apart": false` turns this off.

If the track that you play is also the one selected on the Push, both play it: it has **All Ins** in that time, because with your port alone the Push is silent there and
its pads are dark. Other keyboards reach it too. If its input before was neither **All Ins** nor the Push's port, it has your port alone. Scripts before this change always gave it your port alone.

While a clip records on the track that you play, or is about to, the script turns on the track's Arm button. Without it, the recording ends when the user selects another
track on the Push. The MIDI track that is selected on the Push gets Arm too in that time. Else the Push takes its own track for not armed: its pads are silent, and its **Note** button ends your recording.
A recording on the Push and one of yours can go on together. When the recording has ended, the script turns Arm off again. An Arm that the user turned on stays, and one that the user turns off stays off. The recording goes on
after `give`, and also if the add-on ends. This is for clips, not for a recording in the arrangement. For the track that you play, `track.get` and the topics say `arm: true` in that time.

The same happens when you arm a track with `track.set`: the MIDI track that is selected on the Push gets Arm too, as long as yours is armed. Else the Push says "Press [Note] to arm the track", and its pads are silent.
You do not hear of this second Arm: `track.get`, `track.list`, `session.get` and the topics say `arm: false` for that track, until the user or an add-on arms it. A track that the user armed in Live or on the Push changes nothing: there, the rule of the Push stays.

One case ends your recording: the Push is in Note mode, and the user presses the button of another MIDI track on it. The Push then takes Arm off all tracks. This is a rule of the Push. It does the same to a recording of its own.

Errors: `bad_track`, `wrong_track_kind`, `track_frozen`, `bad_routing`, `bad_arg`. Give your notes an end before `give` or another track.

### session
`get {track_offset, track_count, scene_offset, scene_count}`: a window of the clip grid. A slot is
`0` (no clip) or `[color, name, state, length]` (state: 0 stopped, 1 playing, 2 queued, 3 recording).
`fire_clip`, `stop_clip`, `fire_scene {scene, as_selected}`, `stop_all`, `create_clip {track, scene,
length}`, `delete_clip`, `capture_scene`, `select_scene`, `select_clip_slot`, `create_scene`,
`duplicate_scene`, `delete_scene`, `set_scene {scene, name, color, tempo}`.

For an add-on with a track of its own. What is selected on the Push stays:

- `copy_clip {track, scene, to_track, to_scene}`: over the clip that is there, too. Errors: `no_clip`, `wrong_track_kind`, `bad_target` (a group
  track, or the same slot), `track_frozen`.
- `duplicate_clip {track, scene}`: into the next free slot. Makes a scene if there is none. Answers `{scene}`.
- `new {track}`: stops the track, and picks the next empty slot. Makes a scene if there is none. Answers `{scene, scene_id, track_id}`.
- `record {track, scene, length, only_empty, only_end}`: answers `{does}`. An empty slot: `record`, for `length` beats, or until you say it again (`end`). The track
  must be armed, or be played with `play.take`: else `not_armed`. A slot with a MIDI clip: `overdub`, and `stop` when you say it again. With `"only_empty": true` a slot
  with a clip gives `slot_taken`. With `"only_end": true` a clip that does not record is left alone, and the answer is `end`.
  The end turns Live's overdub off, as on the Push. Only while another track records too, overdub stays on: it is one switch for all tracks.
- `select_clip_slot` takes a `clip_id` alone, too. This one does change the selection on the Push.
- `duplicate_scene` with `"id:N"` answers `{scene, id}`.

Live records one bar at least. For a shorter `length` the script makes the loop shorter when the recording ends. While a clip records with no end, its
`length` and `loop_end` are 63072000. `copy_clip`, `duplicate_clip`, `clip.quantize`, `crop`, `duplicate_loop`, `double` and `copy_notes` answer `recording` for it. If other tracks are armed by hand, Live's overdub is on for them too.

### device
`list {track, path, chain}`, `params {track, device, offset, count}`, `set_param {track, device, index,
value | norm}`, `set_active {on}`, `select`, `selected`, `plugins`, `delete`, `move {to_index, to_track}`,
`chains`, `set_chain {chain, mute, solo, name, volume, pan}`, `reset_param` (the start value; a list of choices has none: `refused`).

`delete`, `select` and `set_active` take a `device_id` too, also of a device in a rack. `move {device_id, by: -1 | 1}` moves it one place in its track or
chain and answers `{index}`. Live can refuse it (`refused`).

`selected` returns `{track, device, name}`. If the device is inside a rack, `device` is -1 and `path` names it
(script 0.7.0 and later). A device on a return chain of a rack has no `path`.

`plugins` returns `{track, name, plugins}`: the VST3 and VST2 plugins of the selection. That is the selected device
itself, or all plugins inside a selected rack, 32 at most. Each one is `{path, name, plugin}`: `name` is the name in
Live, `plugin` the plugin's own name. `path` is `null` if the device has no path. Script 0.7.0 and later.

### clip
`get`, `set {name, color, looping, muted, loop_start, loop_end, start_marker, end_marker,
launch_mode, launch_quantization, legato, velocity_amount (MIDI), gain, pitch_coarse, pitch_fine,
warping, warp_mode (audio)}`, `fire`, `stop`, `quantize {grid, amount}`, `crop`, `duplicate_loop`,
`notes {from_pitch, pitch_span, from_time, time_span}`, `add_notes {notes: [{pitch, start, duration,
velocity, mute}]}`, `remove_notes {same range}`, `convert_options`,
`convert {kind: "harmony"|"melody"|"drums"|"simpler"|"drum_rack"}` (audio clips). `harmony`, `melody` and
`drums` make a new MIDI track with a MIDI clip; `simpler` and `drum_rack` make a new track with a Simpler or a
Drum Rack. Track indexes after the source shift by one. By `clip_id`, the selection on the Push comes back, also for
`harmony`, `melody` and `drums`, where the new track comes about 2 seconds later.

`set` also takes `start`, `end`, `pitch`, `fine` and `signature: [n, d]`, the names of the topic `own.clip`. A value that Live does not take is
`refused` for these, and `failed` for the older names.

`quantize`: `grid` has the same numbers as `record_quantize`, 1 to 8. With `pitch`, only the notes of this pitch.

- `edit_notes {add: [{pitch, start, length, velocity, mute, chance}], change: [{id, ...}], remove: [id]}`: all or nothing. Answers `{added: [id]}`, or `busy` while an edit of the arrangement runs. The `id` of
  a note is in the topic `own.notes`. It counts only for its clip.
- `copy_notes {from, to, at, pitch}`: the notes that start in this part, once more at `at`.
- `double`: the loop twice as long, with its notes twice (MIDI).
- `transpose {by, pitches}`: all notes, or only those of `pitches`. An audio clip: its pitch. `bad_arg` if a note would leave 0 to 127.
- `clear_automation {param_id}`: for one parameter, or for all.

| Number | `launch_mode` | `launch_quantization` | `warp_mode` |
|---|---|---|---|
| 0 | Trigger | Global | Beats |
| 1 | Gate | None | Tones |
| 2 | Toggle | 8 bars | Texture |
| 3 | Repeat | 4 bars | Re-Pitch |
| 4 | | 2 bars | Complex |
| 5 | | 1 bar | REX (only for such a file) |
| 6 | | 1/2 | Complex Pro |
| 7 to 14 | | 1/2T, 1/4, 1/4T, 1/8, 1/8T, 1/16, 1/16T, 1/32 | |

### notes
`scale`, `set_scale {root, name, mode}`, `drum_pads {track, device, filled}` (`filled: true` lists only
pads that hold a chain; each pad has the `color` and `chain_id` of its first chain, or `null`), `copy_drum_pad {device_id, from, to}` (notes; what is on `to` goes), `clear_drum_pad {note}` (what is on the pad goes),
`set_drum_pad {note, mute, solo}`, `select_drum_pad {note}`,
`pad_to_track {note}` (a new MIDI track with that pad's chain, inserted after the source track),
`slices` (Simpler), `set_simpler {playback_mode: 0 classic | 1 one-shot | 2 slicing}`,
`slices_to_drum_rack` (the Simpler must be in slicing mode; it becomes a Drum Rack on the same track).

### browser
`load {name, scope}`, `load_sample {name}`, `load_uri {uri}`, `load_plugin {plugin, preset}`,
`list_plugins`, `dump {root, depth}`. A load returns when Live has loaded the item, or why not.

One folder at a time:

- `open {item, offset, count}`: what is in the folder `item`. Without `item`: the roots. Answers `{item, name, total, items}`, 100 items at most. Each one has
  `item` (a number of the script), `name`, `folder` (it can be opened: a device with presets too), `loadable`, `device`, and `kind` if Live says it:
  `instrument`, `audio_effect`, `midi_effect`, `plugin`, `preset`, `sample`, `clip`, `midi_file`, `groove` or `set`. A root has `key` in place of `kind`:
  `sounds`, `drums`, `instruments`, `audio_effects`, `midi_effects`, `max_for_live`, `plugins`, `clips`, `samples`, `packs`, `user_library`, `user_folders`,
  `current_project`, `colors`. The key is the same in each language of Live. The numbers are valid until 512 more folders were opened. Then: `gone`.
- `preview {item}`, `preview_stop`.
- `load_on {item, track}`: loads it on this track. What is selected on the Push comes back. The place: `replace`, `after` or `before` with a `device_id`, also in
  a rack, or `pad` with a note of the first drum rack of the track (`device_id`: another drum rack). Without a place: at the end.
  A sample on an audio track becomes a clip in `scene`, or in the next empty slot from the selected scene on.

A Set (`kind` is `set`) cannot be loaded: `not_loadable`. A device in place of another: `replace` is for the same kind. Live puts an instrument in the place of the instrument, an effect
behind it, and a MIDI effect in front. With an effect in `replace`, `after` or `before`, an instrument does not go there.

`load_on` answers `{device_id, track, track_id, placed}`, and `scene` and `clip_id` for a clip. Live puts an instrument for an audio track, and each clip with
devices (`.alc`), on a **new** track. `placed` is `false` then, and `track` says where it is. `replace` deletes the old device only
if the new one stands beside it or in its place, and all others stand where they were. `device_id` is `null` if there is no device (yet). A preset for the instrument that is there already keeps the `device_id`.
To replace an effect is two steps of Undo in Live, all other loads are one.
The first sample in a Set without clips changes the tempo of the Set to its own. That is Live. Undo takes it back.

### listen
`get`, `on {port}`, `off`: the silent MIDI track that follows the selected track (used by Stacks).

### arrangement
`snapshot`, `position`, `bta`, `loop_toggle`, `punch_in_toggle`, `punch_out_toggle`,
`select_clip {track, start}`: selects the arrangement clip on `track` (an index) that starts at `start` (beats). The
track becomes the selected track and the clip shows in the Detail view. Errors: `bad_track`, `bad_arg`, `no_clip`.

In the snapshot, each track has `muted` (a list of indexes into `clips`) and `frozen`. `order` is a number for the list
of tracks: it is another one after a track was added, deleted or moved, and in another Set. The position has `record`
(true if Live's record mode is on).

`edit {op, ...}` changes the arrangement. Times and lengths are in beats. A clip is `[track, start, end]`, as in the
snapshot. Send `order` from the snapshot too: if the tracks have another order now, the edit is refused with
`clip_changed`. Without it, an edit can change a clip on another track.

| `op` | Fields | What it does |
|---|---|---|
| `move` | `clips`, `by`, `tracks` | Moves the clips by `by` beats and `tracks` tracks (a negative number is up) |
| `copy` | `clips`, `by`, `tracks` | The same, and the clips stay |
| `delete` | `clips` | Deletes the clips |
| `split` | `clips`, `at` | Cuts each clip at the beat `at` |
| `length` | `clips`, `by` | Makes the clips longer or shorter at the end. A longer clip stops where the next clip starts |
| `mute` | `clips`, `on` | Turns the clips off (`true`) or on |
| `make` | `track`, `start`, `length` | Makes an empty MIDI clip |
| `place` | `track`, `scene`, `to_track`, `start` | Copies a Session clip into the arrangement |
| `section_copy` | `start`, `end`, `to`, `name` | Copies this part of the song on all tracks. `name`: name of the locator at the new place, or `""` for no locator |
| `section_clear` | `start`, `end` | Deletes this part of the song on all tracks. The rest of the song does not move |
| `locator` | `at`, `name` | Adds a locator, or deletes the one that is there. Live puts a new locator on the nearest 1/16 (0.25 beats) |

A clip that comes to a place where another clip is replaces that part of it. The rest of the other clip stays.

The answer and the topic `edit` are `{n, state, error, clips, notes}`. `n` counts the edits. `state` is `running`, `done` or
`failed` (`none` before the first edit). `clips` are the clips to select next. `notes` has `no_locator` if no locator
was set because Live was playing. A small edit is `done` in the answer. An edit of more than 16 clips, or with a
locator, takes more than one tick: wait for the topic. `notes` has `pieces_left` if Live did not delete a piece (see
below). Until an edit ends, `transport.undo` and `transport.redo` answer `busy`, and the topic `arrangement` keeps the song
from before.

Each edit is one step for Live's Undo. An edit that fails halfway is taken back. If something else changes in Live during a
long edit, Live makes more than one step of it. `transport.undo` then takes back the whole edit. The Undo button of the
Push takes back one step for each press.

A new clip that comes within 0.001 beat of the edge of another clip, or of the start of the song, meets it exactly.

Errors in the answer, and then nothing has changed: `busy` (an edit is running), `clip_changed` (no clip with this track,
start and end is there now), `bad_target` (a group track, or no such track), `track_frozen`, `recording` (the track is
recording), `wrong_track_kind`, `not_warped` (an audio clip without Warp cannot get longer), `song_too_long` (a clip ends
after beat 30000), `too_many`, `playing` (a locator cannot be set while Live plays), `no_clip`, `bad_arg`.

An edit that fails later has `failed` as `error`, or `not_warped`: an audio clip without Warp cannot be cut in a song where
the tempo changes. Both are taken back.

The script makes pieces of clips after beat 40000 and deletes them again before the edit ends. The automation in a clip
moves with it, and goes when the clip is deleted. The play position stays where it was.

### modes
`get`, `focus {view}`, `show {view}`, `hide {view}`, `toggle_browse`, `set {follow_song, draw_mode}`.
Views: `Browser`, `Arranger`, `Session`, `Detail`, `Detail/Clip`, `Detail/DeviceChain`.

### meters
`get`: output levels (left, right) for tracks, returns and master.

### usage
`get`: how full Live is, `{average, peak, tracks}` (script 0.8.0 and later). `average` and `peak` are percent of the time that Live has for each block of
sound. It is the number in the corner of Live on a computer. At 100 the sound breaks up. Windows plugins count too: their work is in another process,
so the processor time of Live alone does not show it. `tracks`: the 3 tracks that cost the most, the first one first, `{ref, id, name, impact}`.
`impact` is Live's `performance_impact`. We do not know its unit: use it only to compare tracks. An empty track has up to 0.008.
`failed`: this Live does not say it.

### undo
`end`: the turn of the knob is over (see "Undo").

### own
For an add-on that shows one track, device and clip of its own, whatever is selected on the Push. There is one for all add-ons.

`set {track, device_id, clip_id, window: {track, scene, tracks, scenes}, notes: {from, to}}` changes only the keys that are there, and answers all of them.
`null` is none. `"track": "selected"` is the track selected on the Push, `"device_id": "selected"` the device that is selected on the own track, and
`"clip_id": "playing"` the clip that plays on the own track: these follow Live. A window has 64 x 64 at most. After `set`, each topic that shows a
changed key comes once more. Something that is not there is no error: the topic says `null`, once.

The data is in the topics:

| Topic | Data |
|---|---|
| `own.window` | `{track, scene, total_tracks, total_scenes, tracks, scenes, grid}`. `tracks`: `{id, ref, name, color, kind, playing, fired, arm, mute, solo}`. `scenes`: `{id, name, color, triggered}`. `grid[scene][track]`: `{id, name, color, playing, triggered, recording, midi}`, `null` (empty) or `false` (empty, no stop button) |
| `own.track` | as `track.get` without `meters`, and `devices: [{id, name, class, type, on, chains, drums, instrument}]` (`type`: 1 instrument, 2 audio effect, 4 MIDI effect; `chains`: how many; `instrument`: only for a rack, the class of the first instrument in it, or `null`), `drum_rack` (the `id` of the first one, also in a rack), `playing_slot`, `fired_slot`, `clip_id`. `volume`, `pan` and `sends` have `id` and `auto` |
| `own.device` | `{id, name, class, type, on, track, index, path, params, chains, drums, macros, parent, siblings, banks}`. `banks`: `[{name, params}]`, the pages of Live's table for control surfaces: `params` are up to 8 places in the list `params` of this message, `null` is an empty knob. Parameters that are on no page of the table come behind it, on `More 1`, `More 2` and so on. These pages stay the same when a mode of the device changes. They have no parameter that the table shows in another mode only. A knob can change with the value of another parameter. No `banks` for racks, plugins, devices that Live has no pages for, and Max devices without banks. `params`: as `device.params`, with `id`, `default` and `auto` (0 no automation, 1 it plays, 2 turned by hand). `path`: the racks and chains around it, from the track down. `chains`: `{id, name, color, mute, solo, volume, devices}`, no `volume` if there are more than 32. `devices` and `siblings`: `{id, name, type, on, chains}`. `parent`: `{device_id, chain_id}` or `null` |
| `own.clip` | `{id, track, scene, name, color, midi, length, looping, loop_start, loop_end, start, end, signature, launch_mode, launch_quantization, legato, muted, playing, triggered, recording, overdub, automation}`, and for audio `warping, warp_mode, gain, gain_text, pitch, fine` |
| `own.play` | `{playing, beat, tempo, pos}`: `pos` is the place in the own clip, in beats, or `null` |
| `own.notes` | `{clip_id, from, to, notes: [[id, pitch, start, length, velocity, mute, chance]]}`. 2000 at most, then `more: true` |
| `own.drums` | the first drum rack of the own track, also in a rack: `{device_id, selected, pads: [{note, name, mute, solo, color, chain_id}]}`, only pads with a sound. `selected` is the note of the pad selected in Live |
| `own.slices` | the first Simpler in slicing mode on the own track, not in a rack: the `notes.slices` data and `device_id`. The first slice plays with note 36 |

### debug
`dir {root: "Live"|"song"|"app", path}`: names of Live's Python API (read only). Use it to check that
this Live has a property before you rely on it.

## Topics

| Topic | Data | Interval |
|---|---|---|
| `tempo` | `{tempo}` | every tick |
| `transport` | the `transport.get` data | every tick |
| `position`, `arrangement` | the playhead position, and the arrangement snapshot (at once after an `edit`) | every tick, about 1 s |
| `edit` | the state of the last `arrangement.edit` | every tick |
| `scale` | the `notes.scale` data | 5 ticks |
| `tracks` | the `track.list` data | 5 ticks |
| `session` | the `session.get` data (24 tracks x 40 scenes) | 3 ticks |
| `device` | the selected device and its parameters | 2 ticks |
| `selection` | selected track, scene, device, detail clip, focused view | 2 ticks |
| `meters` | the `meters.get` data | every tick |
| `usage` | the `usage.get` data | 10 ticks |
| `own.play` | see `own` | every tick |
| `own.window`, `own.track`, `own.device`, `own.clip` | see `own` | 2 ticks |
| `own.notes` | see `own` | 3 ticks |
| `own.drums`, `own.slices` | see `own` | 5 ticks |

A tick is about 100 ms (Live calls the script about 10 times a second).

## How fast an answer comes

Between two ticks, a timer of Live (`Live.Base.Timer`, 10 ms) reads the sockets, runs the requests and
sends the answers. So a request does not wait for the next tick. Topics are still built on the tick only.

After each run, the timer rests for 20 times as long as the run took. So requests use about 5% of Live's
time at most between the ticks. A client that sends many slow requests gets its answers on the tick, as
before script 0.6.3. If Live has no such timer, Live's log says `no timer`, and all answers come on the tick.

`remote-script/tests/latency.py` measures the time to an answer. It only reads.

## Example: Braids

[push-hack-braids](https://github.com/federico-pepe/push-hack-braids) uses the script in three ways. Its web page
has a button that calls `track.ensure` twice: once for an audio track named "Braids" (`input_type` `Ext. In`, the
`input_channel` the virtual card uses, `output_type` `Main`, `monitoring` 0) and once for a MIDI track named "Braids
MIDI" (`output_type` `Braids MIDI In`, a port the hack itself opens). If Live offers exactly one stereo pair on
`Ext. In`, it takes that pair and sets its own channel offset to match. It subscribes to `tracks` and `meters` and
shows the meter of the "Braids" track as its Volume fader. The one thing the script cannot do for it is enable the
audio input in Live: the Push Hack Virtual Audio card in Push's audio preferences (card mode), or Link and Link Audio
(Link mode, the default). The track it makes uses the virtual card, so in Link mode the user gives the track the input
`PushHack` by hand.

## What was checked on a Push

Script 0.3.0, Live 12.4.15b7. All reads, and these writes on a test Set: track name, volume and
pan; a device loaded, a parameter set; a clip created, notes added, quantized and removed, a clip
fired; the metronome; view focus; a drum kit loaded with its 16 pads and rack chains (read, mute,
select, a pad moved to a track); a sample loaded into a Simpler, its slices read, slicing mode set and
the Simpler converted to a Drum Rack; an audio clip converted with `harmony`, `melody`, `drums`,
`simpler` and `drum_rack`. Not checked: Windows and macOS Live (the code is the same Python), and a very
large Set (topics have a time budget for it).

Script 0.6.3, Live 12.4.17, an empty Set. An answer came after 7 ms (median, requests with random gaps between them), with
0.6.2 after 54 to 60 ms. Live used no more processor time while no client asked. One Undo took back one
`arrangement.edit`, small or over many ticks. When a new Set was opened, a client stayed connected, and its answers and
topics went on.

Script 0.7.0, Live 13.0b32 (AbletonOS 4.2), a small test Set: all commands and topics of `own`, `undo`, and the new ones of `session`, `clip`,
`device`, `track`, `notes`, `transport` and `browser`, with the steps of Undo of each. In that Live, a recording that a script
deletes, and then Undo, ended Live if both were in one step. Since 0.7.0 they are two steps.
A new track that got another input 1 ms after it was made ended Live each time. After 16 ms and more it never did (60 tracks). With the wait of 0.7.0, 60 new tracks with an input, sent as fast as possible, did no harm.

Times in Live on that Push, for one build: `own.window` 0.6 ms for 8 x 8, 2 ms for 16 x 16 and 31 ms for 64 x 64 full of clips (so it comes about every
0.7 seconds then), `own.track` 0.5 ms, `own.device` 1 ms with 195 parameters and 4.5 ms for a drum rack with 128 chains, `own.drums` 0.2 to 0.6 ms, the others 0.1 ms.
All eight topics together, with 8 x 8, a drum kit and a Set that plays, take 1.7 % of Live's time, and the whole script 3.1 %. A
command that changes one value takes less than 1 ms. A new, copied or deleted clip takes 5 to 25 ms, a scene 60 ms, a track 90 to 115 ms, an effect 70 ms, a kit
700 ms: that is Live's own time. `browser.open` takes 1 to 9 ms, 32 ms for Samples (5250 items), and 40 ms for the effects the first time.

## Limits and safety

- A request that would change the Set (clips, notes, devices, tracks) is one Live can undo with
  Live's own undo.
- It does not delete tracks.
- `session.get` asks for at most 2000 cells; `clip.notes` returns at most 2000 notes.
- Every Live call runs on Live's engine thread. A hack must not call in a tight loop: use topics.
