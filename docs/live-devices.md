# Live devices from hacks

A hack can show its sound engines in Live as normal devices. The user finds
them in Push's browser, edits them in Push's device view, plays them with the
pads, saves them with the Set and automates them. The engine still runs in the
hack's own process, not in Live's. If the hack crashes, Live goes on and the
device plays silence.

The code is in the crate [`push-device`](../crates/push-device/README.md).

## How it works

```
Live                                    the hack's process
+-------------------------------+       +----------------------------------+
| a track: [<Hack> Device] ...  |       | push_device::Server              |
|   the livedevice plugin       | shm   |   one realtime thread per device |
|   (VST3), one per device      | <---> |   Provider::open(class)          |
|                               | sock  |   Sound::process(block)          |
+-------------------------------+       +----------------------------------+
```

- **The plugin** is one VST3 binary for every hack:
  `crates/push-device/plugin/livedevice.so` (C++, on Steinberg's VST3 SDK, which is
  MIT). It is built into the hack, which installs it as `/data/.vst3/<Name>.vst3`, with a
  `livedevice.json` that names the hack's socket and class file. Live sees one
  plugin class per device the hack describes.
- **Each audio block** goes through shared memory (`/dev/shm/<hack>-dev-<n>`):
  MIDI in, parameter changes, the transport, audio in. The hack answers with
  audio out and MIDI out. The plugin waits at most half a block. When the
  answer is late, the plugin plays silence for that block. Live never waits.
- **The control socket** creates and closes devices and carries their state.
  When Live quits or crashes, the socket closes and the hack frees the devices.

## Use it in a hack

```rust
use push_device::{Class, Config, Kind, Param, start};

// 1. Describe the devices. "my-hack", the kind and "synth" make the number that Sets save: never change them.
let synth = Class::new("my-hack", Kind::Instrument, "synth", "My Synth", vec![
    Param::float("Cutoff", 0., 1., 0.8).unit("%"),
    Param::list("Wave", &["Saw", "Square"], 0),
], &[&[0, 1]]); // one page on Push

// 2. Install and serve them. Keep `server` as long as your add-on runs.
let server = start(&Config::new("my-hack", "MyHack", "My Hack"), vec![synth], MyProvider)?;
println!("{}", server.devices()); // what each device did
```

A `Provider` makes one device each time Live asks: a `Sound` and a `State`.
`Sound::process` gets a `Block`: `events` (MIDI in), `params` (what changed,
from 0 to 1), `input` and `output` (left and right), `time` (does Live play,
tempo, beat), `midi` (MIDI out) and `changed` (tells Live that you changed a
parameter). It runs on a realtime thread at Live's own audio priority. It must
not wait, take memory, print or touch files. A `State` is what Live saves in
the Set. It is called in other threads than the sound.

Notes, pitch bend, mod wheel (CC 1), pressure, sustain (CC 64) and slide (CC 74)
come in `events` on the channel that Live sent them on. With MPE each finger has
a channel of its own, so its bend, pressure and slide belong to the note on that
channel. A `Sound` that does not know MPE must take these messages from all
channels, not only from channel 1. VST3 gives the plugin no other controllers.
Live sends MPE to a plugin only when MPE is on for that device, and it is off in a
new one. Then only the bend of the touch strip arrives, on channel 1, and the
pads' pressure comes as pressure of one note (seen with Live 13.0b32).

The plugin does not wait without end: 2 seconds for `State::save` (then Live keeps the
state from before), 3 seconds for `State::load`, 20 seconds for `Provider::open`. After
that it asks for a new device. So load big files in a thread of your own. An error of
`load` goes into the log of the add-on.

If the user has a plugin or a rack with your name, it stays, and yours is not written.

Put `"live_devices": "MyHack"` (the name of the plugin) in the hack's `hack.json`.
When the user removes the hack, push-catalog then removes its browser
entries. See [Remove a hack](#remove-a-hack).

The example [`devices.rs`](../crates/push-device/examples/devices.rs) has all three useful
kinds and runs on the Push as it is.

## Device kinds

| Kind | Buses | In Push's browser |
|------|-------|-------------------|
| `Instrument` | MIDI in, audio out | an Instrument Rack in *Instruments/<folder>* |
| `Effect` | audio in and out, MIDI in | an Audio Effect Rack in *Audio Effects/<folder>* |
| `Midi` | MIDI in, MIDI out, silent audio out | an Instrument Rack. Another track takes its notes with *MIDI From* |
| `MidiEffect` | MIDI in and out, no audio | none: see below |

**MIDI effects.** Live on Push has no slot for a MIDI effect from another
maker. Live 13.0b25 scans a VST3 with MIDI in, MIDI out and no audio as an
audio effect, as Live 12 does. Use the kind `Midi`: put the device on its own
track, and on the track it should play, set *MIDI From* to
`<that track>` and `<rack> | <device> | <plugin>`. This drives Live's own
instruments too.

## Your view instead of Push's device view

A hack can also draw its own view of its devices on Push's screen (a Push
Hack Home app, `surface` in `hack.json`). With `"device_view": true` in
`surface` and `live_devices` set, push-manager shows that view instead of
Push's device view whenever one of the hack's devices is selected, and the
user switches it per app (Home's `DEVICE` button). Device View, pressed in
it, goes to Push's own device view and back. Details: push-manager's
README, "The device view".

## Rules that come from measurements

All measured on a Push 3 with Live 13.0b25 on 2026-11-14.

- **Live scans plugins only when it starts.** A changed class file needs a
  Live restart. `start` gives the plugin a new date after a change, so Live
  looks at it again then.
- **Banks.** Push shows a plugin's mapped parameters 8 at a time and names the
  pages "Bank 1", "Bank 2", and so on. To see the list, press the selected
  device's button above the screen. `Class::new` fills each bank to whole pages
  with placeholder parameters, so your bank N is Push's Bank N. A placeholder
  shows as an empty slot.
- **List each parameter once.** Live keeps a separate value for every entry
  in a rack's parameter list. A parameter listed twice shows a stale value in
  one of the two places. `Class::new` makes sure of it.
- **Defaults are real.** When Live loads a device, it sends the plugin's
  default values to it. If the start value of a `Param` is not the engine's real starting
  value, the device loads with that value instead (a synth at volume 0).
- **Do not remove a plugin while Live recovers a Set that used it.** When Live recovers a Set
  after a crash, it replays the Set's history. If a plugin in that history is
  gone, Live 13.0b25 crashes while it restores the Set.

## Remove a hack

`push-catalog remove` deletes the hack and the browser entries it wrote in
its folders (the `presets` list in the bundle's `livedevice.json`). It
removes only the files that a `.livedevice-presets` manifest lists, in those
folders or in any folder under them, then the folders left empty. A rack the
user saved there stays: Push's Save puts a device preset beside the rack it
came from. `start` keeps the manifest of each folder that it writes, and
removes an old entry only when the manifest lists it and the user has not
saved over it. A hack that writes racks of its own under its folders lists
them in a `.livedevice-presets` of that folder, a JSON list of file names. Last goes the
plugin bundle `/data/.vst3/<Name>.vst3`, if it has a `livedevice.json`. Live
runs on with the files it has open, and drops the devices from Push's browser
at its next start. Sets that use them then open without them. The Catalog page
says so before it removes. Remove no hack just before Live restarts after a
crash: Live 13.0b25 crashed when it recovered a Set whose plugin was gone.
Push Manager's own restart lets Live quit, so there is nothing to recover.

## Test

- `cargo test -p push-device` covers classes, banks, the layout of a block (it
  compares the C header with the Rust numbers), the browser entries, and a
  made-up plugin that talks to a real server. It also compares with
  `tests/rec/devices.txt`: what the Go library of before did. In Docker, as
  on Linux: `NATIVE=1 scripts/rust-program.sh --test push-device`.
- `crates/push-device/plugin/build.sh` builds `livedevice.so` in Docker
  (Ubuntu 22.04, the same glibc as the Push). Then it runs Steinberg's
  validator and a playtest of each device of the example. The playtest also
  checks that bend, mod wheel, pressure, sustain and slide of all 16 channels
  have a parameter of their own.
  `build.sh test` checks the committed binary without building it. Both work
  on a copy of the files and build from clean, so no old file or object can
  get in. A new `livedevice.so` replaces the old one only if all tests passed.
- On the Push, `scripts/restart-live.sh` (as root) restarts Live
  with no one at the Push: Live saves its preferences, stops, and the Push's
  launcher starts it again. The script answers Yes when Live asks "Would you
  like to recover your work?". It never answers when Live says it crashed
  again while recovering: then it stops and someone decides on the Push.

## Not done

- Push names plugin banks "Bank N". A hack cannot give them names.
- The plugin's parameter list is fixed when Live loads the bundle.
- A `MidiEffect` waits for a Live that hosts MIDI-effect plugins.
