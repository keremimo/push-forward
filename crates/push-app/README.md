# push-app

What every add-on in Rust needs: the session with Push Hack Home, pictures, buttons and lights, and the line to Live.
Use it with `push-draw` (drawing) and `push-midi` (MIDI).

It is small, and has only what an add-on already needed. Not in here yet, but in `core/` for Go: `SurfaceLeave`,
`SurfaceInput`, pads that stay with Live, the device view, audio, Live devices, harmony and web pages.

Start with [`examples/smallest.rs`](examples/smallest.rs). How to set up the repository is in
[docs/adding-a-hack.md](../../docs/adding-a-hack.md), "In Rust".

| Part | What it does |
|---|---|
| `run`, `App`, `News`, `Out` | The threads and the loop. Your `App` gets news and answers with pictures, lights and lines for Live |
| `script::Script` | Numbers your questions to Live, finds the answers, turns topics on and off, and sees when Live hangs. For an add-on that talks to Live |
| `home`, `http`, `live` | The connections alone, for an add-on that cannot use `run` |

What `run` takes care of:

- Presses come only while the screen is yours. A picture or a light at any other time is dropped.
- If Push Manager is slow, it gets only the newest picture.
- Push Manager, Live and the Push itself may go away and come back at any time. Your `App` hears when the screen is
  gone (`Blur`), when Live is gone or back, and when the Push is back (`Push`).
- While the screen is not yours, the loop sleeps. There is no `Tick`.
- `/dev/snd` stays closed for the first 30 seconds after power on (USB-A, see `push-midi`).

What you take care of:

- Never wait in `App::on`. All of your add-on runs in that one thread. For long work make a thread of your own.
- After `Focus` and after `Push`, send all lights. Else send only what changed.
- Send the card only when it changes, at most twice a second.
- With `Script`: pass on each `News::Live` (`hear`) and each `News::Tick` (`tick`), then send what `take` gives. Ask only
  while `state()` is `Ready`.
- Text on the screen is ASCII.

Tests: `cargo test -p push-app`. They need no Push and no Live.
