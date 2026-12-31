# Push Display Hook (`push-display`)

`LD_PRELOAD` hook (shared library in Rust, `push_hook.so`) injected into the **Push3 process only** (the
constructor checks `/proc/self/comm == Push3`). It gives push-manager control of the Push 3 display and can
neutralize MIDI into Live. Not a daemon — it lives inside Push3.

> **⚠️ No hook during an Ableton OS update.** Push3 flashes co-processor firmware over the same
> `libusb_bulk_transfer` path this hook interposes; an active hook **freezes the device mid-update**. There
> is no in-process kill-switch (an `LD_PRELOAD` interposition can't be removed from a running process).
> Before an update, run `./scripts/uninstall.sh` (the sure way), or press **Prepare for update** (not yet
> seen with a real update). Both ways: then turn the Push off and on. After the update, run
> `./scripts/install.sh` if you uninstalled, or `./scripts/install.sh --repair` if you used Prepare. See [MANUAL.md](../../MANUAL.md#before-an-abletonos-update).

## What it does

- **Display** — intercepts `libusb_bulk_transfer` to overlay or fully replace Push's display frames.
- **MIDI neutralization** — intercepts `snd_seq_event_input` from `libasound`; when `midiflt->enabled`,
  overwrites each event's `type` with `0` (`SND_SEQ_EVENT_NONE`) so Live sees no input. SysEx (`0x82`) and
  Active Sensing (`0x28`) always pass through. Buttons listed in `pass_cc` (for example Play 85 and
  Record 86) still reach Live.
- **LED hold-back** — while `midiflt->enabled`, Push3's own pad and button LED writes are held back, so a
  hack that owns the surface keeps its colours. Push3 writes them as note and controller events straight
  to its `/dev/snd/seq` file descriptor, so the hook filters `write()` on that descriptor (in Push3 only).
  Pass-through buttons keep Live's light. SysEx passes.
- **LED memory** — the hook notes each light that Push3 sends in the shared file `lights`, also while it
  holds the light back. Push3 sends a light only when it changes, so nobody else knows them all. When the
  filter goes off, push-manager sends Live's lights again from this file, at once.
- **Pad region** — `midipass` can name a rectangle of pads that stay with the hack. Then Live gets all
  other pads with their pressure, and the touch strip, while the filter is on. See `midipass` below.
- **A release follows its press** — while the filter is on, the release and the pressure of a pad go
  where its press went, also when the pass lists changed in between. So the note of a pad that you hold
  while a hack takes the pads ends when you lift the finger. (Before, the hook held this release back.)
  And a pad of the hack that you hold while Live gets the pads back sends nothing to Live. In all other
  cases the hook decides as it did before regions. When the filter goes off, Live gets every event again,
  as before, also the release of a pad that the hack had.
- **Filter file retry** — if `midiflt` cannot be opened (for example a root-owned file), the hook tries
  again every 2 seconds instead of staying without a filter until Push3 restarts.
- **8s boot grace** — for its first 8 seconds the hook leaves the screen alone in the modes 1 and 2.
- **Splash** — in mode 3 the hook shows the picture in `framebuf` only in its first 12 seconds, also in the
  first 8. Only Push Manager uses it, at power on. It ends by itself, also if Push Manager hangs. An older
  hook does not know the mode and shows Live.
- **No picture of its own** — at a start of the Push, the screen is the Push app's. The hook paints only when
  a hack or Push Manager asks for the screen.

## Injection

`/etc/init.d/push3` gets one line before its `start-stop-daemon` line. The line runs `start-guard`
and sets `LD_PRELOAD` only when the guard prints the path of `push_hook.so`. The env propagates
Python launcher → Push3. `service.initd` writes the line, as a new copy of `push3` that is checked
and then moved in place. The uninstall removes it. The exact text is in
[`docs/push3-internals.md`](../../docs/push3-internals.md), "Safe start".

## Start check

| File | Job |
|---|---|
| `start-guard` | Runs before each start of the Push app. Says if the hook is loaded. Any trouble: no hook. `start-guard planned` notes a restart of our own |
| `guard-watch` | Started by the guard with the hook. Tells a healthy start from a crash loop. Restarts nothing |
| `known-os` | AbletonOS versions on which this hook was tested on a real Push |
| `service.initd` | `start` and `patch` (put the line in, never restart), `unpatch` (take the line out, never restart), `apply` and `restart` (put the line in and restart once), `stop` (take the line out, restart once if it was there and the Push app runs), `status`. The last line on the Push is the layout number, which Push Manager reads before an update |

The hook is left out after **Prepare for update**, after a crash loop or three starts in a row
that did not stay up for a minute, on an AbletonOS version that is not known or allowed, and when
the check itself is broken. The state files are listed in `docs/push3-internals.md`.

The Push must have a `timeout` program. Without it the guard could hold the start of Live. So
`service.initd` then puts no line in, takes an old one out, and ends with exit code 5. The
screen is off after the next start, and `install.sh` says why. Before an AbletonOS update, use
`uninstall.sh` on such a Push.

**Limit:** the line gives the guard 3 seconds with `timeout`. BusyBox `timeout` ends only the
guard's shell. A child of it that hangs, for example on a stuck disk, can hold the start longer
than 3 seconds.

## The Plugins category

Push's Add Device list leaves out its **Plugins** category when no Live window exists.
The hook shows it when the file `show-plugins` exists in this hack's folder on the
Push. Push Manager and both installers make this file (see
[docs/vst3-on-push3.md](../../docs/vst3-on-push3.md#pushs-own-plugins-category)). The flag is read when the Push app starts, so a change needs a restart. `/opt`
does not change.

The browser object of the Push app keeps a value `_faceless`. The hook changes this value
from `True` to `False`. No code of Ableton changes, on the disk or in memory.

1. The Push app opens a file of Python's own library, `logging/__init__.py`. The hook
   gives it a copy in memory, with `hook/src/plugins.py` added at the end.
2. The script starts one thread. Every 50 ms the thread counts the references to the
   class `Push2.browser_component.BrowserComponent`. Each browser object holds one.
3. When the count goes up, the thread searches for the new object, at most once per
   second. It sets the value only if it is exactly `True`.

- The search is one call, `gc.get_referrers`. No other Python thread runs during the
  call, and the answer is a short list. The thread holds an object of the Push app only
  for a few steps. If the app drops the object in just that moment, it is destroyed in
  our thread. This is very unlikely, but not impossible.
- Something else can hold the class for a moment, for example a constructor that still
  runs. So after a search that finds nothing, the thread searches once more 5 seconds
  later. If many searches find nothing, they come only every 5 seconds.
- An object without `_faceless`, or with another value in it, is left alone. The thread
  goes on with the others.
- Python can keep a compiled copy of a file in `__pycache__`. Our script must never get
  into `/opt`. So if the Push app may write to the `logging` folder or its
  `__pycache__`, the hook gives it the real file.
- `Push2.push2.Push2` has a `_faceless` too. The script never touches it.
- When something else is not as expected, the script writes one line in the log and stops.
  The Push app then works as Ableton made it, and the category stays hidden.
- In a second Python interpreter of the same app, the script starts no thread.
- The script must be plain Python: a syntax error in it would break `logging`, and with
  it the Push app. Run `make test-plugins` after each change.

| Line in the hook log | Meaning |
|---|---|
| `browser: waiting for Push's browser` | The Push app got the file with the script |
| `browser: Plugins category on` | The value was set for the first time. This comes after the first press of Add |
| `browser: Plugins category left alone (...)` | Nothing was changed, or nothing more will be. The reason is in the brackets |
| `browser: Plugins category goes on (no _xxsubinterpreters: ...)` | Python could not say if this is a second interpreter. The script runs as in the first one. Always there on AbletonOS 4.2: its Python 3.14 has no such module |

## Shared memory (control surface for push-manager)

Four world-writable (`0666`) files, created by the hook constructor on first load. push-manager mmaps them
R/W (`mirror` and `lights`: read-only). **The layouts are in `crates/push-shm`, for the hook and push-manager.**

`framebuf` — `/data/push-hack/hacks/push-display/framebuf` (655,376 bytes):

```c
typedef struct __attribute__((packed)) {
    uint32_t magic;          // 0x50555348 ("PUSH")
    uint32_t version;        // 1 (SHM_VERSION in crates/push-shm; our updater compares it with the release)
    uint32_t mode;           // 0=passthrough, 1=bar overlay, 2=full takeover, 3=splash (first 12 s only)
    uint32_t frame_seq;      // incremented by push-manager on each frame write
    uint8_t  pixels[655360]; // raw BGR565 (960×160, stride 1024); hook applies XOR on copy
} push_display_shm_t;        // total 655376 bytes
```

`mirror` — `/data/push-hack/hacks/push-display/mirror` (327,696 bytes). The hook copies the frame it
sends to the screen here, after any bar or takeover change, so it holds what the panel shows in every mode.
The hook is the only writer. push-manager maps it read-only and serves it as a live page on
`GET /api/display/mirror`. The cost in the hook is one 320 KB `memcpy` per frame. If the file cannot be
opened, the hook logs it once and the display path is unchanged.

```c
typedef struct __attribute__((packed)) {
    uint32_t magic;          // 0x4D495252 ("MIRR")
    uint32_t version;        // 1 (MIRROR_VERSION; separate from SHM_VERSION)
    uint32_t seq;            // seqlock: odd while a frame is written, even when whole
    uint32_t reserved;
    uint8_t  pixels[327680]; // one frame, wire bytes (XOR still applied)
} push_mirror_t;
```

`midiflt` — `/data/push-hack/hacks/push-display/midiflt` (16 bytes):

```c
typedef struct __attribute__((packed)) {
    uint32_t magic;      // 0x4D464C54 ("MFLT")
    uint8_t  enabled;    // 0=passthrough, 1=intercept active
    uint8_t  pass_cc[11];// bit n of pass_cc[n/8]: CC n (0-87) still reaches Live
} push_midiflt_shm_t;
```

`pass_cc` was reserved padding before, so an older writer leaves it zero, which means "pass
nothing". The file must be writable by `ableton` (Push3 runs as that user); push-manager keeps it
at mode 0666, owned like its folder.

`midipass` — `/data/push-hack/hacks/push-display/midipass` (16 bytes). push-manager makes it. The hook
only reads it, and only while the filter is on.

```c
typedef struct __attribute__((packed)) {
    uint32_t magic;      // 0x5341504D ("MPAS")
    uint8_t  pads;       // not 0: all pads, their pressure, bend and slide, and the touch strip still reach Live
    uint8_t  pass_hi[5]; // bit n of pass_hi[n/8]: CC 88+n still reaches Live
    uint8_t  region[5];  // 0xA5, column, row, width, height: pads that stay with the hack
    uint8_t  reserved;
} push_midipass_shm_t;
```

In MPE mode, slide is CC 74 on the channel of the pad (2-16). It passes with `pads`. CC 74 on channel 1 is
encoder 4, and goes by the pass lists.

A region counts only with `pads` 0, and only if it lies inside the 8 x 8 pads. Column 0 is the left one,
row 0 the bottom one: the pad of note `n` (36-99) is in column `(n - 36) % 8` and row `(n - 36) / 8`.
While a region is set:

| Event from the Push | Does Live get it? |
|---|---|
| Press of a pad outside the region | Yes |
| Press of a pad inside the region | No |
| Release of a pad, and the pressure of one pad | It goes where the press went |
| Touch strip (pitch bend, or CC 1, on channel 1) | Yes |
| Pitch bend, pressure and CC 74 on the channels 2-16 (MPE: one finger on each) | Yes, but not while a finger on the region has that channel |
| One pressure for all pads (on channel 1) | Yes, but not while only fingers on the region are down |
| Buttons and encoders | As the pass lists say, as always |

The light of a pad outside the region passes. A light inside is held back and noted in `lights`.

The hook notes which pads are down also while the filter is off. So a pad that is held when a region is
set still sends its release to Live. This holds without a region too: see "A release follows its press"
above.

Limits:

- The hook only lets an event pass or holds it back. It sends nothing itself. If the pads send one
  pressure for all pads, and the last pad of Live goes up while a finger is on the region, Live keeps the
  last pressure value until the next one passes.
- The rows about the channels 2-16 and about one pressure for all pads follow the MPE standard. A
  standalone Push 3 in MPE mode sends bend, slide and pressure that way, recorded on 2026-12-30 (see
  [push3-button-map.md](../../docs/push3-button-map.md), "Notes").
- push-manager writes the bytes one after the other while the hook reads them. It writes them in an
  order in which the pads are, after each byte, as before or as after the change. Only from one region to
  another there is a moment with no region. The hook copies the file byte by byte too, so one event in
  these nanoseconds can meet a mix. The worst case is one press that goes to the wrong side. Its release
  follows it.

An older hook does not look at `region`. With `pads` 0 it holds all pads back. A hook that knows regions
has the text `push_hook can: pad region` in its file. Rule for push-manager: look for this text in the
`push_hook.so` that the running Push3 has loaded, and set a region only then. (push-manager does so for
an app that asks for a part of the pads, `daemon/src/screen/window/hook.rs`.) The hook does not say it in a shared file: a file from an older hook would keep the word,
and the hook changes no byte of an existing `mirror` when it starts.

The file stays on the disk. An older push-manager knows no regions and would leave one where it is. So
when push-manager's worker ends, its watcher takes the mark out of the file, after "off" in `midiflt`.

`lights` — `/data/push-hack/hacks/push-display/lights` (1,040 bytes). What Push3 wants each light to be.
Only the hook writes it, and it empties it at each start of Push3. Hacks do not read it.

```c
typedef struct {
    uint32_t magic;      // 0x4C495445 ("LITE"), written last
    uint32_t version;    // 1 (LIGHTS_VERSION; separate from SHM_VERSION)
    uint32_t pid;        // the Push3 that writes here
    uint32_t boot;       // first 8 digits of boot_id: a pid counts only in one boot
    uint32_t all[256];   // 0-127: note n. 128-255: CC n - 128
} push_lights_t;
```

Each light is one word, the low byte first: 1 if it is known, the first colour, the second colour, the MIDI
channel of the movement (0: none, 1-5: one shot, 6-10: pulse, 11-15: blink). `pid` and `boot` show if the
file is of the Push3 that runs now. An older hook does not write this file, and leaves an old one as it was.

Applying a new `push_hook.so` needs a Push3 restart. `/etc/init.d/push3 stop` is `kill -9`: after
it, Live reports a crash and offers recovery at the next start. So `install.sh` and this hack's
service ask Live to quit first. If the Set has changes, Live asks on the Push if it should save, and
the script waits 60 seconds for the answer. Without an answer it stops Live the hard way, and Live
offers to recover the Set at its next start. See `docs/push3-internals.md`, "Restarting Push3 safely".

Display geometry, protocol, and the XOR shaping are documented in
[`../../docs/push3-internals.md`](../../docs/push3-internals.md).

## Build

`make test-guard` tests the guard, the watcher, the service and the install scripts in dash and BusyBox (Docker). It never contacts a Push.

`make test-rust` tests the hook (`cargo test`, then `push_hook.so` in Docker; needs Rust, `python3.11` and `python3.14` on your computer: the Push app has 3.11 on AbletonOS 3 and 3.14 on 4.2). `make test-plugins` runs only the test of the script that shows the Plugins category. `make test-compare HOOK_A=before.so` gives the same input to two builds of the hook and compares all that comes out. Do it after a change that must not change what the hook does.

`make` builds `push_hook.so` for linux/amd64 in Docker (no Rust needed). Commit the file too:

```bash
cd hacks/push-display && make
```

## Deploy

```bash
./scripts/install.sh --hack push-display --build   # build + deploy via framework
hacks/push-display/deploy.sh                        # standalone re-deploy
```

`push_hook.so` is copied as `root`, with the start check files; the `service.initd` puts its line into
`/etc/init.d/push3`. **Requires a Push3 restart** to take effect (hook loads when Push3 next starts).

Log: `/data/push-hack/logs/push-hook.log`.

## Update

An update of this software from Push Manager replaces `push_hook.so` and the start check files (`start-guard`, `guard-watch`, `known-os`) on disk when the release has different files. A release that needs a higher layout number than this Push has is not installed this way. It needs `install.sh`. The scripts are checked with `sh -n` first, and the folder `guard/` is not touched. Order and way back: push-manager README, "Updates".

A new `guard-watch` must work with the `start-guard` of the release before: the Push app can start in the middle of an update. The running Push3 keeps the old hook until Push3 restarts. The updater never restarts Push3.

Each release lists the `SHM_VERSION` of its hook in `manifest.json` (`shm_protocol`). If that number differs from the hook that Push3 has loaded now, the update refuses. Restart Push first, then update. Change `SHM_VERSION` in `crates/push-shm/src/lib.rs` when you change the shared-memory layout.

## Risk

Hook bugs can crash Push3 / Live. Keep it minimal and always call through to the real libusb. Reference
implementation for the shadow-buffer + callback pattern:
[schwung-spi](https://github.com/charlesvestal/schwung-spi) (Ableton Move, SPI).
