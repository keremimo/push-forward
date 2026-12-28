# push-device

The instruments and effects of an add-on as devices in Live. The sound is made in the add-on's own process. How it
works, and what we measured: [docs/live-devices.md](../../docs/live-devices.md).

Start with [`examples/devices.rs`](examples/devices.rs): an instrument, an effect and a device that sends notes.

| Part | What it does |
|---|---|
| `Class`, `Param`, `Kind` | What Live must know before it loads a device: name, parameters, pages |
| `Config`, `start` | Installs the plugin and the entries in Push's browser, and serves the devices. Drop the answer, and all devices are gone |
| `Provider` | You write it: makes one device each time Live asks |
| `Sound`, `Block` | You write `Sound`: it makes one block of sound. `Block::new` gives you one for your tests |
| `State` | You write it: what Live saves in the Set |

What `start` takes care of:

- The plugin is in your program, so you ship no file for it.
- A file is written only when it changed. Live looks at a plugin again only after a change of `classes`.
- A rack that the user saved in your folder stays, also under the name of one of yours.
- Each device has a thread that goes before all normal ones, as Live's own. If one crashes, only that device is silent.
- A sample that is no number goes to Live as 0.

What you take care of:

- In `Sound::process`: never wait, take no memory, print nothing, open nothing. Live waits for half a block.
- Do not change the first three arguments of `Class::new` later. They make the number that Sets have.
- The start value of a `Param` is the one your engine really starts with. Live sends it to each new device.

`plugin/` has the plugin for Live (C++). After a change there, run `plugin/build.sh` and commit the new `livedevice.so`.
All `unsafe` is in `src/sys.rs`.
