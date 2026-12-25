# Architecture

This document describes the internal structure of `push-hack`: the deploy
framework, the hack layout convention, the shared `core/` library, and each
core hack's file layout. For safety rules, build/deploy commands, and quick
facts, see [CLAUDE.md](../CLAUDE.md). For HTTP routes and wire protocols, see
[api-reference.md](api-reference.md).

## Framework layer (`scripts/`, `lib/`)

The deploy system works over SSH. `lib/common.sh` holds the shared SSH
helpers: `push_exec` and `push_exec_root` use `-n` to stop stdin consumption
in loops. The library also detects Push paths and installs or removes
services.

Push uses sysvinit, not systemd. Stop a service before you copy its binary
over SCP — a running binary is locked on Linux. The framework copies regular
binaries as user `ableton`. It copies `.so` files as `root`, through
`push_copy_root`.

A Push OS update can regenerate the SSH host key of the device.
`check_host_key()` in `lib/common.sh` detects the string `REMOTE HOST
IDENTIFICATION HAS CHANGED` and asks the user. Only after a yes it runs
`ssh-keygen -R` and connects again. With `--yes` or `--dry-run` it stops.
Every script that connects to the Push calls it, most through
`check_connection()`.

## Name and addresses (`brand.env`)

`brand.env` in the repo root holds the product's name and all its addresses, as
plain `KEY="value"` lines: `NAME`, `SLUG`, `REPO`, `UPDATE_URL`, `CATALOG_URL`,
`HOME_URL`, `HELP_URL`, `BRIDGE_URL`. An empty `UPDATE_URL` means: this build never asks for
updates. An empty `REPO` means: we have no repo at GitHub yet. An empty
`BRIDGE_URL` means: Windows plugins cannot be turned on, except with the file in
`parts/` (see "Wine and yabridge").

- The Makefile of push-manager stamps them into the program (package `brand`).
  The one of push-catalog stamps the name.
- `install.sh` writes `CATALOG_URL` into the `hack.json` of push-catalog.
- `lib/common.sh` and `scripts/package-release.sh` source the file.

The folder `/data/push-hack`, the service names and the Go module path do not
come from this file. Hacks rely on them.

## Hack structure (`hacks/<hack-id>/`)

Each hack folder holds:

- `hack.json` — metadata: id, name, version, port, allowed_roots, binary,
  enabled.
- `service.initd` — an optional custom init.d template. Placeholders:
  `{{SVC_NAME}}`, `{{HACK_DIR}}`, `{{LOG_DIR}}`, `{{PORT}}`, `{{LAYOUT}}`
  (the layout number from `releasemeta.json`, for the three core services).
- `remote-script/` — an optional payload. `install.sh` copies it to
  `<remote_hack_dir>/remote-script`.

`install.sh` deploys the binary to `/data/push-hack/hacks/<id>/` and
registers the service at `/etc/init.d/push-hack-<id>`.

After an AbletonOS update, `/etc` is new and `/data` is kept.
`install.sh --repair` puts back the start check files, the three core services
and the line in `push3`, runs `push-catalog -repair` for the catalog hacks, and
restarts the Push app once. It copies no programs.

## Core shared library (`core/`)

`core/` is a nested Go module
(`github.com/federico-pepe/ableton-push-hack/core`, its own `go.mod`).
push-manager pulls it in with `require` + `replace ../../../core`, so it
always builds against the `core/` in the same commit. Hacks in their own
repos (automation, keyboard-visualizer, and the other catalog hacks) and
`push-tethered-app` pin a tagged version (`core/vX.Y.Z`) with no `replace`.
Go resolves the tag from GitHub. A `core/` change reaches those repos only
after a new tag and a pin bump in each repo. See
[core/README.md](../core/README.md).

See `discovery/push-core-refactor.md` for the extraction plan and the
reasoning behind it.

| Package | Contents |
|---|---|
| `core/push3` | Zero-import Push 3 facts: the full button and encoder MIDI map (`buttons.go`), a 128-entry named LED palette plus `ColorByName` (`colors.go`), display geometry `VisW`/`VisH`/`Stride`/`FrameBytes`/`TotalBytes` (`geometry.go`), and encoder helpers `IsEncoderCC`/`DecodeRel`/`ScaleVal`/`ClampInt` (`encoder.go`, tested in `encoder_test.go`). push-manager's `push3_buttons.go` re-exports the button and encoder constants as package-`main` aliases (`const CCShift = push3.CCShift`, and so on), so its roughly 180 existing call sites across `midi.go` and `ui_shadow.go` did not need to change. `core/push3` stays the single source of truth. |
| `core/gfx`, `core/gfx/text` | `gfx` holds stdlib-only image primitives (`FillRect`, `DrawIcon`). `gfx/text` holds the only consumer of `golang.org/x/image` (`DrawText`, `TextWidth`, `Truncate`, `basicfont`), split out so automation's and keyboard-visualizer's zero-external-dependency binaries stay that way — checked with `go list -deps`. Everything drawn through `gfx/text` must be ASCII; see [CLAUDE.md's "Drawing text" rule](../CLAUDE.md#drawing-text--ascii-only). |
| `core/gfx/widgets` | Shared Shadow-UI drawing components built on `gfx` and `gfx/text`: `Theme` (a named color palette), `SoftButton`/`DrawBotStrip` (button state driven by semantics, not by matching label text), `ListRow`/`ListView`/`RenderList` (a scrollable list with breadcrumb and scrollbar — a generalized form of push-manager's `FilePanel`/`BrowserPanel`), `KVRow`/`DrawKVRows` (label:value rows — a generalized form of `StatsPanel`/`MidiPanel`), `DrawTouchHeader`/`HeaderCol`/`DimImage`/`DrawOnOffBox` (the overlay Push shows while you touch a knob or press a button above the screen: the screen dims, then each of the 8 columns shows the button function with an On/Off box, the knob name and its value), and ahead-of-need primitives (`DrawBorder`/`DrawMeter`/`DrawArc`, `Knob`). It works only on plain `image.NRGBA` — no shared memory, no hack-specific state — so any hack that draws on Push's screen can use it. See `discovery/shadow-ui-component-framework.md`. All 4 push-manager panels use it now; the `Panel` interface's old `BotStrip()` method is gone, replaced by `SoftBotStrip()`. |
| `core/display` | `codec.go` holds `ToBGR565`/`FromBGR565` pixel codecs, `DecodeRGBA` (a no-allocation decode into a caller-owned `*image.RGBA`) and `ToWire` (the XOR) (tested in `codec_test.go` for the duplicate-frame invariant, stride padding, and round-trip). `shm.go` holds the `Shm` struct, which wraps the push_hook.so shared-memory mmap (`Ensure`/`Connected`/`Mode`/`SetMode`/`ReadFrame`/`WritePixels`/`CompareAndSetMode`/`FrameSeq`). It opens with `os.O_RDWR` and no `O_CREATE` — push_hook.c is the sole creator, push-manager is the sole writer (see "Display-owning hacks" in CLAUDE.md). `mirror.go` holds `Mirror`: a read-only (`PROT_READ`, no `O_CREATE`) view of the hook's `mirror` file, with a seqlock `Read` that removes the wire XOR. push-manager is the only consumer; other hacks reach the display through `core/pmclient` instead. `usb.go` holds `USB` (`OpenUSB`/`Set`/`Close`): it claims the screen's USB interface over usbfs and sends frames to endpoint `0x01` itself, at up to 30 fps, and resends the last frame every 500 ms so the screen does not go dark. Use it only while Push3 is stopped, since Push3 claims the same interface. `ToWire` (in `codec.go`) applies the screen's XOR pattern. |
| `core/display` | `codec.go` holds `ToBGR565`/`FromBGR565` pixel codecs and `EncodeFrame` (one frame from a 960x160 NRGBA, no allocation; the raw-frame path) (tested in `codec_test.go` for the duplicate-frame invariant, stride padding, and round-trip). `shm.go` holds the `Shm` struct, which wraps the push_hook.so shared-memory mmap (`Ensure`/`Connected`/`Mode`/`SetMode`/`ReadFrame`/`WritePixels`/`CompareAndSetMode`/`FrameSeq`). It opens with `os.O_RDWR` and no `O_CREATE` — push_hook.c is the sole creator, push-manager is the sole writer (see "Display-owning hacks" in CLAUDE.md). push-manager is the only consumer; other hacks reach the display through `core/pmclient` instead. |
| `core/httpx` | `WithLogging`, `WithCORS(allowMethods, next)` (allowMethods is the one setting that differs per hack, pinned by `middleware_test.go`), `JSON`, `Error`, `NewServer` (a 30s read / 5min write / 120s idle timeout set), and `ServeEmbedded` (the single-file `handleUI` shared by automation and keyboard-visualizer; push-manager's three-file UI keeps its own handler). |
| `core/hackcfg` | `Config` and `Load(path, defaultPort)` — the minimal id/name/version/port shape that automation and keyboard-visualizer both used. push-manager's config is a strict superset (it adds allowed_roots, settings, `~` expansion) and stays separate. |
| `core/sse` | A generic `Broker[T]` (`Register`/`Unregister`/`Broadcast`) plus a `Serve[T]` SSE HTTP helper. `NewBroker`'s `pruneDropped` parameter keeps a real behavioral difference: automation drops a client whose channel is full (`true`); keyboard-visualizer does not (`false`). Pinned by `broker_test.go`. |
| `core/pmclient` | An HTTP client for push-manager's display and tempo API — `SetMode`, `PushImage`, `Push` (raw frame when push-manager has it, PNG when not), `PushFrame` (raw frames, about 1 ms each), `DisplayStatus` (with the display `Mode`), `SetMidiFilter`, `SetMidiFilterPass` (intercept with pass-through buttons), `MidiFilterStatus` (tells whether push-manager supports hacks that own the surface), `Tempo`, `LiveScale` (the Set's scale, through Browser Bridge), `LiveListen` (the listen track, for the notes played on Push). It turns the "display-owning hacks go through push-manager's HTTP API" rule into one the compiler enforces. Used by keyboard-visualizer (display takeover, dependency watcher) and automation (BPM poll fallback). |
| `core/harmony` | Push Hack Harmony, one app telling others what it plays over MIDI: the SysEx message (`Encode`, `Decode`, ALIVE, BYE), chord names from notes (`Detect`, `Grouper`), a key finder, chord roles and scales. No I/O. The wire format and the rules for senders and followers are in [harmony-sync.md](harmony-sync.md). Stacks sends. |
| `core/audiobus` | The audio bus: many hacks play through the one loopback card. `Server` (in the mixer of push-audio-loopback) accepts clients, mixes them in float into each client's channel pair, and `Mix` takes no lock and allocates nothing. `Client` (in an audio hack) writes stereo float blocks into a shared-memory ring and reconnects by itself. `ring.go` is the one-writer one-reader ring in a `/dev/shm` file. Design and measurements: [audio-bus.md](audio-bus.md). Since `core/v0.5.5` a client can declare inputs (`OpenWithInputs`) and read them (`Client.Read`), and the server writes them (`Server.Inputs`, `Input.Write`). In Link mode the service reads each client's pair on its own and sends it to a Link sink. `abusrec` records an input. See [`docs/audio-bus.md`](docs/audio-bus.md). |
| `core/livedevice` | Live devices from a hack. The engine runs in the hack's process; the device in Live is the `livedevice` VST3 plugin (`vst3/`, C++ on the VST3 SDK, committed as `livedevice.so` and built by `vst3/build.sh` in Docker), one binary that every hack installs under its own name with a `livedevice.json`. One audio block at a time goes through `/dev/shm/<hack>-dev-<n>` (`ipc.go`, the same layout as `vst3/source/livedevice_ipc.h`, checked by `ipc_test.go`); the plugin waits at most half a block, then plays silence. `Server` serves the control socket and one realtime thread per device. `PadBanks` lays banks out on Push's pages of 8, `WritePresets` writes the racks Push's browser lists (the same template as `scripts/VST`). Example hack `cmd/ldexample`; `tools/restart-live.sh` restarts Live with no one at the Push. Guide: [live-devices.md](live-devices.md). |
| `core/alsapcm` (HWParams) | `ReadHWParams(card)` reads the format that Live negotiated on the loopback card (channels, rate, period, buffer) from `/proc/asound`. The mixer uses it. Hacks that write the card directly use it too. |
| `core/alsaseq` | The ALSA sequencer layer: `/dev/snd/seq` ioctls, no cgo. `const.go` holds the kernel ABI (ioctl numbers, struct offsets, event types), moved verbatim and diffed against all three hacks' prior copies. `bootsettle.go` holds `WaitForBootSettle`, which defers `/dev/snd` access past the USB-A cold-boot enumeration window. `client.go` holds `Client`/`Open`/`CreatePort`/`SetName`/`Subscribe`/`Unsubscribe`/`Addr`/`FD`/`Close`. `event.go` holds `WriteEvent`/`SendCC`/`SendNote`/`SendSysEx`. `midi.go` holds `EncodeMIDI`/`DecodeMIDI`/`SendMIDI`, which turn raw MIDI bytes into events and back, and `Subscribers`, the address for sending to every port connected to yours. `ports.go` holds `Port`/`ParseClients`/`EnumPorts`/`FindByName`, tested against `testdata/seq_clients_*.txt` fixtures (a bare case and a shifted-client-number case, both hand-made, plus `seq_clients_device_v323.txt`, captured off a real Push 3 on AbletonOS v3.23). `reader.go` holds the `Handler` interface plus `Walk`/`ReadLoop` — the shared event decoder that fixed automation's SysEx desync bug (its own walker had no variable-length branch; `reader_test.go`'s `TestWalkFixedVarlenFixed` is the regression test). |

## Shared Rust crates (`crates/`)

Push Manager moves from Go to Rust in steps. Its base is ready first, as small
crates. `hacks/push-manager/daemon/` uses all of them
(see "The part in Rust" below). Design and decisions:
[the plan](../plans/2026-12-23-rust-screen-midi-drawing.md).

`core/` is frozen: hacks pin it by tag, so it stays, but only bug fixes go in.
New shared code for our own programs goes into the crates.

| Crate | Contents | In place of |
|---|---|---|
| `push-draw` | Draws the screen: `Canvas`, `text`, `widgets`, `palette`, `layout`, and the pixel formats (`encode`, `decode`, `to_wire`). Same pixels as Go. No `unsafe`, no new memory while it draws | `core/gfx`, colors of `core/push3`, `core/display/codec.go` |
| `push-midi` | The ALSA sequencer with our own system calls: list of ports, sending (`Out`), one loop for all listeners (`listen`), names of buttons and pads. Nothing opens `/dev/snd` before 30 s of uptime: `Out::open` and `listen` want a value that only `wait_settled` gives | `core/alsaseq`, buttons and encoders of `core/push3` |
| `push-screen` | The files shared with the screen hook: `Screen` (`framebuf`), `Watch` (`framebuf`, only for reading), `Mirror` (`mirror`), `Filter` (`midiflt` and `midipass`). And `Usb`: the screen while Push3 is stopped | `core/display/{shm,mirror,usb}.go`, the mapping code of Push Manager |
| `push-shm` | The layout of the shared files. The hook uses it too | |
| `plugin-link` | A VST3 that Live loads in front of a real plugin. See "The live link" below | |
| `compare` | Not a crate: the recordings of what the Go code does, and the tools that make them ([README](../crates/compare/README.md)) | |

How `push-screen` works:

- `ensure` connects, with at most one try in 5 s. `recheck` runs on a slow timer.
  If Push Display was installed anew, it takes the new file and drops the old
  one. If `recheck` says true, the caller gives the screen and the buttons back to
  Live: the new Push app does not know about us.
- `Screen::watch` gives a `Watch`. It maps `framebuf` read-only and has no method that
  writes, so the compiler keeps the rule "one program draws". `read_whole` compares
  both halves of the file, and tries again up to 10 times if a frame is just being
  written.
- `framebuf` and `mirror` are made by the hook only. `midiflt` and `midipass` are
  made here if they are missing, with real disk space, mode 0666 and the owner of
  the folder. They are never made shorter.
- A file that is missing, too short or not ready counts as not connected. The size
  is looked at before each use, because a touch behind the end of a mapped file
  ends the program (SIGBUS).
- `Filter::set` writes "on" and the pass lists in one step. `recheck` cannot change the
  files in between. A new `midiflt` starts off, and the old one is switched
  off before it is given up. If only `midipass` is new, it gets the last list. If
  `midipass` cannot be made, each `recheck` tries again.
- If Push3 starts again on the same files (for example after a crash), `recheck` is
  false. The hook gives the screen to Live, but the filter stays on, so Live gets no
  buttons. `Screen::restarted` says true once. The caller must then give the screen and
  the buttons back to Live, as after `recheck`. Ask on the same timer, and write a frame
  before you take the buttons: without a frame a restart cannot be seen. A true
  `Screen::recheck` clears this answer, so `recheck() || restarted()` on a `Screen`
  says one event only once.
- Only one program may draw, through one `Screen`: frames from a second one can hide a
  restart of Push3.
- `midiflt` and `midipass` are never opened through a link. The folder belongs to user
  `ableton`, and Push Manager runs as root.
- `unsafe` is only in `src/map.rs` (the mapping) and `src/usbfs.rs` (the USB calls),
  and in the test that counts memory. No reference ever points into a mapping.

## Push Manager (`hacks/push-manager/`)

A Go binary with no runtime dependencies, about 8-15MB RSS, on port 7701. See
`hacks/push-manager/README.md` for the full API and
[api-reference.md](api-reference.md) for its routes.

| File | Role |
|------|------|
| `src/main.go` | HTTP server, routes, middleware. |
| `src/files.go` | Filesystem operations, for the Files tab on the Push, and for the routes when the Rust part does not answer them (see "The part in Rust"). Follows the links of each path, checks it against the allowed roots, and then works through `os.Root`. |
| `src/stats.go` | For the time when the Rust part does not answer `/api/stats`: CPU, memory, disk, uptime, and IP stats, plus top processes. `watchedProcs()` combines a fixed set (Ableton Index, Live, Push3) with every currently installed hack that has a binary, read live off each `hack.json`. An installed or removed hack appears or disappears from the CPU breakdown with no push-manager restart. |
| `src/presets.go` | (The Rust part does this; this code is for when it is not used.) The preset index. It scans `.adv`/`.adg` files under Core Library, Factory Packs, and User Library, with an in-memory cache plus `presets.json`. `QueryPresets(PresetFilter)` and `presetFacets()` read it. Metadata (favourites, tags) lives in `preset_meta.json`. |
| `src/live_bridge.go` | (The Rust part does this; this code is for when it is not used.) A one-shot JSON client to `127.0.0.1:7704` (the PushHack Remote Script): `bridgeCall(ns, cmd, args)` sends one request and returns the reply's data, with a longer timeout for loads. A load now returns when Live has loaded the item, or why not (`not_found`, `not_loadable`), instead of an enqueue ack. `liveLoad(name, category)` sends `browser.load` with the category as `scope`. `livePlugins()` sends `browser.list_plugins` and `livePluginLoad(plugin, preset)` sends `browser.load_plugin`. Also: `livePlay()`, `liveStop()`, `liveIsPlaying()`, `liveTempo()`, `liveBeat()`. |
| `src/display.go` | The shared-memory bridge to push_hook.so — a thin wrapper over `core/display.Shm` (`var shm = &coredisplay.Shm{}`). `shmGetMode`/`shmSetMode`/`shmReadFrame`/`shmWritePixels` delegate straight through, so `ui_shadow.go`'s call sites did not need to change. `src/sharedfiles.go` looks every 5 seconds if `framebuf`, `mirror`, `midiflt` or `midipass` is another file than the mapped one (push-display was installed anew), connects to the new one, and gives the surface back to Live. Three modes: 0 = passthrough, 1 = bar, 2 = takeover. The OSD subsystem (single-line and multi-line renderers) has no second consumer and stayed local. A startup splash shows on each fresh hook attach, through `Shm.OnConnect`; `src/hookage.go` makes it wait until Push3 is past the hook's 8-second boot grace, so the starfield is drawn. A screenshot reads the framebuffer back with `shmReadFrame` plus `bgr565ToImage` (which calls `core/display.FromBGR565`) and encodes it with `png.Encode`. (`src/display_mirror.go` serves `GET /api/display/mirror`, a page that draws the panel's real picture into a canvas, and `/api/display/mirror/frame`, one PNG, both from the hook's `mirror` file through `core/display.Mirror`.) It captures only push-manager-owned frames (Shadow UI, OSD, or a pushed image), not the native Ableton UI — passthrough mode never copies that UI into shared memory. `setDirectDisplay` (`POST /api/display/direct`) adds a second output for when Push3 is stopped: `shmWritePixels` then also hands each frame to `core/display.USB`. Direct mode means another app owns the screen and buttons, so turning it on closes the Shadow UI and turns MIDI intercept off. While it is on, `shadowUIStart` and the MIDI chords do nothing. |
| `src/midi.go` | The ALSA seq subscriber and LED output, built on `core/alsaseq`. Boot-settle: `alsaseq.WaitForBootSettle()` defers `/dev/snd` access until uptime is at least 30s (see USB-A port safety in CLAUDE.md). Auto-detect: `detectPush3Port()` calls `alsaseq.FindByName()` on each connection attempt, which handles a shifted client number (for example 20 instead of 16) when other USB MIDI devices are connected at boot; auto-detect turns off once the user subscribes manually. Also holds the LED config system (trigger, momentary, and exclusive modes, plus animations) and chord handling (Shift+Settings toggles intercept, Shift+Set opens the browser). |
| `src/remap.go` | MIDI remapping. `MidiMapping` maps a source CC/Note to an output CC/Note. `applyRemap()`, called from `processFixedEvent`, transforms a Push control's value and sends it to a user-selected writable ALSA port through `sendSeqCCTo`/`sendSeqNoteTo` (this reuses `midiOut`, the shared `*alsaseq.Client` — no new port opens). An absolute source scales velocity into `[min,max]`. A relative encoder (CC 71-79 or CC 14) accumulates deltas through `push3.DecodeRel` and `remapAccum`, clamped to its range. The feature is gated by `remapEnabled` plus the optional `remapRequireIntercept`, and persists to `midi.json` through `midiPersistData`. |
| `src/update_wire.go`, `src/ui_update.go`, `src/update/`, `src/semver/` | (The Rust part does this; this code is for when it is not used.) Push Hack update check. `update` asks the release list at `UPDATE_URL` (`brand.env`) once a day, or never if it is empty (ETag, back-off, one state file), offers only a release that is signed (`update/sign.go`, keys from `keys/`) and whose layout number this Push has (`update/layout.go`), keeps the two switches in `settings.json`, and serves `/api/update/*`. `semver` orders release numbers (`-alpha` < `-beta` < `-rc` < release). Both are subpackages so their tests run on a Mac; `update_wire.go` starts them. `ui_update.go` is the Shadow UI side: the yellow bar, UPDATE on the 8th under-screen button, and the OK / CANCEL prompt (`update.Prompt`, which holds the button logic and tests on a Mac). `update/apply.go` downloads, verifies and swaps in a release (push-manager, push-catalog, `push_hook.so`, the start check of push-display and the PushHack Remote Script), in a fixed order; `update/finish.go` is the helper that restarts the services and rolls back (run as `push-manager -finish-update`, from the old binary). |
| `src/ui/index.html`, `app.css`, `app.js` | A three-file SPA (all three files are embedded separately at `main.go:19`, not bundled into one). It covers the file browser, display control, MIDI monitor, LED panel, a MIDI mapping panel (learn/manual entry plus a writable-port dropdown), and the preset browser tab. The header's `#hack-links` span (`display:contents`, so each `<a>` stays a flex item of `.header-inner`) fills from `/api/ui/tabs` — one link per installed hack that declares `web_ui` with its Web switch on, Catalog included, so no port is hardcoded. The Display page has a third sub-tab, **Tabs** (`#dtab-tabs`), which edits that same list: up/down reorder (not drag-and-drop, since this page also runs on a phone) plus Shadow/Web checkboxes per entry, with anything past the 8-tab hardware limit greyed out. `uiTabsDirty` stops the 10s poll from overwriting an unsaved edit. |
| `src/ui_shadow.go` | The on-device Shadow UI, at about 30fps on the Push 3 display (raised from 10fps on 2026-08-18; an on-device CPU check is still pending). It has six built-in panels — FilePanel, StatsPanel (the SYSTEM tab), BrowserPanel, PluginsPanel (`src/plugins_panel.go`, below), CatalogPanel (`src/catalog_panel.go`, below) — declared in one data-driven table, `panelDefs` (stable id, label, hack-id dependency, constructor). No tab's screen position is hardcoded: `ui_tabs.go` resolves the user's order and switches into `shadowUI.tabs`, a tab's CC is `CCScreenTopN` of its index, and `shadowRegisterLEDs`/`shadowUIHandleCC`/`drawPanelTabs` all work off that resolved, already-filtered list. `buildTabs()` reuses a surviving tab's existing Panel across a reorder, so a browser cursor or a fetched catalog is not thrown away; `shadowUIReload()` re-resolves the list live when the web UI saves. An external hack's tab enters the same list as a `RemotePanel`. `shadowUISwitchToBrowse` looks the Browse tab up by id, since the user can reorder or switch it off. The first four panels render through `core/gfx/widgets` (`KVRow` for Stats/Midi, `ListView`/`RenderList` for Files/Browser, `SoftButton` for every panel's bottom strip). Icon resolution (`loadSuiIcon`, `iconNameForEntry`, `iconNameForPreset`, reading `/opt/push3/.../Images/Browser/`) and panel-specific input handling (`HandleCC`, cursor and scroll math) stay local by design; see `discovery/shadow-ui-component-framework.md` for that scope decision. MIDI intercept activates the Shadow UI; the Shift+Set chord toggles it. While active, it fully owns the LEDs of the 4 under-screen soft-buttons — the generic trigger/momentary dispatch in `midi.go` is suppressed for CC 20-23 (`isScreenBotCC`), so panels drive them directly. In the Browser panel, SEARCH opens the on-screen keyboard (DONE lights green, then white on exit); FILTER and REFRESH are momentary (green while held, white on release). MidiPanel has a MONITOR sub-view (Bot3): a live event log read from `midiRing`, with soft-buttons toggling the display-filter categories (Bot1-4 for Sens/SysEx/CC/Note, Bot5 for Chan Pressure — the same classification the web UI uses). Extra soft-buttons past the primary 4 use the optional `extraBots` interface (buttons 5-8, CC24-27); `isScreenBotCC` now covers CC20-27. Re-press the MIDI tab to exit the sub-view. The input port is not selectable on-device, since subscribing away from the Push port would kill the Shadow UI's own MIDI feed; change it from the web UI only. |
| `src/led_restore.go` | Brings Push's LEDs back when MIDI intercept turns off. Turning intercept on clears every button and pad LED, and Push3 only re-sends an LED when its own state changes, so the LEDs stayed dark after the Shadow UI closed. `watchInterceptOff` sees intercept go from on to off, waits 600 ms, then sends into Push3's own MIDI input (the ALSA port `Ableton Internal Input`) a Shift press, then the other pad-mode button (Note or Session), then the current one. Shift repaints the buttons, and the mode change repaints the pad grid. The current mode is the last Note or Session press seen while intercept was off (Note if none). It runs only after `clearAllLEDs` set `ledsCleared`. |
| `src/plugins_panel.go` | The PLUGINS tab (needs the PushHack Remote Script). It lists the plugins Live has scanned in nested folders (Push's folder icon, then the VST3 effect icon on plugins), from `loadPluginTree()`. Open a folder with the jog wheel or D-pad right; Back goes up and keeps the cursor. A plugin opens to show its `.vstpreset` presets. The first row of that level is the plugin's default patch. Load sends `browser.load_plugin`, and the plugin appears on the selected track. Button 8 turns VST3 scanning on or off after a two-press confirm (`vst3scan` package; Live restarts). See `docs/vst3-on-push3.md`. |
| `src/plugin_folders_http.go` | Plugin folders: `GET /api/live/plugin-tree`, `GET`/`PUT /api/live/plugin-folders`, `POST /api/live/plugin-folders/{add,remove}`. One lock covers every read-modify-write of `/data/push-hack/plugin-folders.json`. An invalid file shows as a note and is never overwritten by an edit. The note is ASCII only (it is drawn on the Push screen). |
| `src/pluginracks_http.go` | Plugin racks: `GET`/`POST /api/pluginracks`, `POST /api/pluginracks/rebuild`, the on/off setting (`/data/push-hack/pluginracks/settings.json`), one run at a time, and a 3 s timer that syncs when Live's plugin database changed (also once after `waitForBootSettle`). The work is in `src/pluginracks/`. Tests inject fake sync and clear functions. |
| `src/pluginracks/` | Writes one rack per scanned VST3 plugin into two root folders in the User Library, with a manifest, a cache, and a Python helper run as user `ableton` that reads each plugin's parameters. Removes only files the manifest lists, and only while they have no plugin state in them: a rack that the user saved under the same name is no longer ours. It leaves the manifest, and our rack is written beside it as "Name (2)". |
| `src/origin.go` | The check around all routes: a page of another web site cannot change anything and cannot read files or system data (403). It also lists the routes that act on `GET`. |
| `src/plugins_http.go`, `src/plugins_job.go`, `src/plugins_upload.go` | The Plugins page: the `/api/plugins` routes, the state of the one job, and the upload, which goes to disk as it comes in. `plugins_job.go` holds the real paths and what happens at start: fill empty places, start Live if we left it stopped, then clean up. An install also turns on Push's Plugins category and the plugin racks. |
| `src/turns.go` | One thing at a time: jobs, changes and restarts of the Rust part and of our own code, updates, Prepare. And who owns the plugins (`ownPlugins`, `ours`): see "The part in Rust" |
| `src/plugins/` | The work behind that page. No Linux-only code, so `make test-manager` tests it on any computer. See "How plugins are installed" below. |
| `src/plugins/helper/` | Python helpers, built into the binary: `formats.py` (preset formats, also used by `scripts/VST/`), `unpack.py` (archives; `Calm` writes in parts of 4 MiB and never syncs, because Live records to the same disk) and `plugin_job.py` (the command: `unpack`, `scan`, `convert`, `digests`, `originals`, `try`). `originals` makes the maker's format again out of `.vstpreset` files. The Rust part (`plugins/originals.rs`) puts the files where a plugin's own browser looks: first a copy in the job's folder, then the record `originals.json`, then a rename that never replaces a file. So a cut leaves no file that nobody knows. After each removal and restart it compares the record with `state.json` and takes away what belongs to nothing. That is also how older sets get their files: a set of `state.json` that the record does not have. |
| `src/vst3.go`, `src/vst3scan/` | The VST3 scanning switch and the restart of Live. `Ctl.Restart` stops Live, runs a function, and starts Live again. `stack.go` runs `/etc/init.d/push3` with a limit, `boot.go` gives it what a boot gives, `running.go` looks which processes of Live are there, `start.go` waits for the end of the old Live and starts a new one, `guard.go` is the second process that starts Live if push-manager dies. See "How plugins are installed" below. |
| `src/wholefile/` | `Write` replaces a file so that a power cut leaves the whole old or the whole new one: write, sync, rename, sync of the folder. Used for `Preferences.cfg`, its backup and `plugin-folders.json`. |
| `src/safestart_http.go`, `src/ui_safestart.go`, `src/safestart/` | (The Rust part does this; this code is for when it is not used.) Safe start: the `/api/safestart` routes, "Prepare for update" (its button on the SYSTEM tab: `ui_safestart.go`), and the quiet start (web page only) when the Push is prepared and the Push app runs without the hook. `safestart` reads and writes the state files of `push-display/guard/` and tests off the device. |
| `src/plugintree/` | Pure Go, no Linux code, so it tests on any computer (`make test-manager`). Reads and writes `plugin-folders.json` and builds the folder tree from Live's flat plugin list: file order, unscanned plugins skipped, empty folders hidden, a plugin in no folder grouped by vendor. |
| `src/catalog_panel.go` | The CATALOG tab — a thin on-device client of the `push-catalog` hack's HTTP API at `http://127.0.0.1:7702` (hardcoded, same-device only). It never installs anything itself. It polls `/api/catalog` and `/api/installed` (self-healing every 10s while the tab is visible; `/api/installed` returns `[{id, enabled}]`, matching the web UI's own decode), renders a scrollable list through `core/gfx/widgets.RenderList` (the breadcrumb doubles as the selected hack's provenance line — `catalogOrigin` prints `owner/repo` plus `by <author>` when the author is not just the repo owner), tags an installed hack whose `update_available` is true with an `[update: vX]` row (its INSTALL soft-button then relabels to `Update`, since installing over an existing hack already re-extracts and restarts it), and tags an installed-but-disabled hack with `[disabled]`. It posts `/api/install`, `/api/remove`, `/api/enable`, or `/api/disable` for the selected hack from the bottom-strip soft-buttons (Bot1 Install/Update, Bot2 Remove, Bot3 Enable/Disable — all async, so a multi-second download never blocks the render or MIDI threads). It degrades gracefully, with an `EmptyText` message, if `push-catalog` is not installed or not running. |
| `src/ui_tabs.go` | The one ordered list behind both navigations, with two switches per entry (Shadow and Web). `candidateEntries()` merges the built-in `panelDefs` with every installed, enabled hack that declares `web_ui` and/or `shadow_ui` (read live off disk; `hackNav.Enabled` comes from `hacks_nav.go`'s `hackEnabled` — a hack disabled through the catalog is skipped entirely, rather than left as a dead link or tab). `resolveUIEntries()` applies the user's saved order and switches from `<hackdir>/ui_tabs.json`, drops stale ids, and appends any never-seen id that is switched on. `activeShadowTabs()` is the hardware subset — switched on, dependency installed, capped at `maxShadowTabs` (8, since Push has 8 top buttons). Routes: `GET`/`POST /api/ui/tabs`. A `POST` calls `shadowUIReload()`, so a save applies to a running Shadow UI with no restart. The built-in `catalog` entry carries its own menu-bar link (`catalogPort` = 7702, a core-hack fact), so the Catalog link survives an installed catalog that predates `web_ui` or uses a different id. Each entry's `port` is whatever `push-catalog install` wrote into that hack's `hack.json` at install time (`hacks/push-catalog/src/push-catalog.sh`'s `allocate_port`) — collisions are structurally impossible for catalog-installed hacks, so this file carries no conflict detection. Pinned by `ui_tabs_test.go`. The same list feeds Push Hack Home: `homeEntries()` is every app (a hack declaring `surface`) and every shown Shadow tab, the superstar first, then the starred, then the rest in order; `setStarPref()` saves `star` and `super` in `ui_tabs.json` (one superstar). |
| `src/remote_panel.go` | `RemotePanel` — a Shadow UI tab owned by another hack. push-manager acts as a dumb terminal: it GETs `http://127.0.0.1:<port><path>` every 300ms for a `remoteView` (`title`/`status`/`rows`/`cursor`/`buttons`/`hint`), renders it with `core/gfx/widgets.RenderList`, and POSTs every press back as `{cc, value}` — the hack owns all state. This is deliberately not a pixel protocol: encoding and decoding a PNG 30 times a second would cost CPU on a device whose whole point is not stealing CPU from Live. The contract is documented in push-manager's README. |
| `src/surface.go` | Push Hack Home's state machine: who owns Push's screen, buttons and pads. One owner at a time: `outside` (Live, the Shadow UI, or an older hack that takes the surface itself), `home` (the switcher) or `app` (one hack holding a session). Events: `Gesture` (Shift + Help, or Shift + Help, Help for the superstar), `SessionOpen`/`SessionClosed`, `Status`, `Input` (screen only), `Leave`, `Open`, `PowerPress` (the power button's SysEx, from `release.go`), `Tick` (an app that never started). `LegacyAllowed` and `FrameAllowed` decide which display and intercept calls may run. Every side effect goes through the `surfaceIO` interface, so `surface_test.go` runs the machine against a fake device: a transition table, and 10,000 random event sequences checked against the design's rules after every event. Design: `plans/2026-10-17-push-hack-switcher.md`. |
| `src/home.go` | Push Hack Home's screen (`renderHome`, 960x160, ASCII; the stars are drawn), its LEDs (`homeLEDs`: one top-row pad per entry, in its colour) and its buttons and pads (`Surface.HomeCC`, `Surface.HomePad`, `SetShift`). Drawn only when something changes. |
| `src/surface_io.go` | The device side of Push Hack Home: `helpGesture` (Shift + Help, fired on Shift's release; any other button spoils it; Help alone, fired on Help's release, which takes Home or an app back to Live; and Help held `helpHold` (0.5 s), fired by a timer while Help is still down, which opens Home as Shift + Help does), `surfaceInputCC`/`surfaceInputPad` called from `midi.go`'s input path, one goroutine (`runSurface`) that runs every surface event in order, `deviceIO` (the intercept, the display, Home's LEDs, the Shadow UI for tools, push-catalog's `enable` to start a stopped app), and the routes `/api/surface` and `/api/surface/{session,status,input,leave,open,star}`. The session is server-sent events with a write deadline on each write, so an app that stopped reading ends its session. |
| `src/hacks_nav.go` | `hackInstalled(id)` (checked live, shared with `ui_shadow.go`'s `panelAvailable`) and `GET /api/hacks/installed` let the web UI mirror the Shadow UI's own install-gating — a feature button whose dependency is not installed (the preset Browser tab needs the PushHack Remote Script) hides itself, polled live every 10s from `app.js`. It also decodes the nav hooks off each installed `hack.json` — `web_ui` and `shadow_ui`, and `surface` (an app of Push Hack Home: `{label, color}`), sharing one `hackUI` shape (`{label, path}`, with the port read from the hack's own `port`) — which `ui_tabs.go` turns into menu-bar links and Shadow UI tabs. `hackEnabled(id)` mirrors push-catalog.sh's own `cmd_installed` semantics: "enabled" means a boot-autostart `rc<N>.d/S<NN><svc>` symlink exists, not that the hack is currently running (a hack with no init.d service, such as a Remote Script, is always enabled). It is computed fresh into each `hackNav.Enabled`, not read off `hack.json`; `ui_tabs.go` uses it to drop a disabled hack's nav entry entirely instead of leaving a dead link. `hacksDir`/`initdDir`/`rcdGlob` are variables only so `hacks_nav_test.go` can point them at a temp directory. |
| `src/live_log.go` | (The Rust part does this; this code is for when it is not used.) A support-detection marker. It polls `/proc` for the Live process (`findWatchedPIDs`); when a new Live instance appears, it waits an 8s grace period (Live truncates its `Log.txt` on launch), then appends one native-format line — `...: info: push-hack loaded: <id> v<ver>, ...` — to the newest `/data/.config/Ableton/Live */Log.txt`, listing every deployed hack and version (scanned from `/data/push-hack/hacks/*/hack.json`). It re-marks on each Live restart, and works with push-manager alone, independent of push-display. |

### The part in Rust

`hacks/push-manager/daemon/` is the part of Push Manager in Rust. It answers Files, the state of the
Push (`/api/stats`, drives, USB input), the picture of the screen, all about plugins (the Plugins
page, VST3 scanning, plugin racks, plugin folders), updates of Push Hack, safe start, presets, and what is
asked of the Remote Script. It also has Push's screen, buttons, lights and MIDI. The program is embedded in `push-manager`. Go starts it from memory, stays in front on port 7701, and passes the routes to it.
If the part is not there, Go's own code answers, but see below for a slice with one owner. The messages between the two are in
[the plan](../plans/2026-12-23-rust-push-manager-files.md), "Interfaces". What a user sees of it is in
the README of Push Manager, "The part in Rust".

A plain download does not go through Rust: Rust checks and opens the file, gives the open file to Go,
and Go sends it. This saves processor time.

For the live picture the Rust part keeps `framebuf` and `mirror` open, only for reading. In the list of processes it is called `pm-parts`.

The slices `plugins`, `updates` and `presets` have one owner each, Rust or Go (`single` in `rustpart.go`).
Go's own code answers them only when the Rust part never comes back (`failed`), or is not used for them
(`go-parts`): `takeOver` in `src/turns.go`. For `plugins` it gets the lock of `src/plugins/owner.go` first.
`live` has no state: Go answers it in the meantime. The screens in Go ask the owner (`Part.Ask`), read
`presets.json`, or show the last `update` message. The Rust part asks Go over the control link:

The slice `screen` has one owner too: all that draws on Push's screen, holds MIDI ports, reads buttons and
sets lights. The owner is the only one that writes `framebuf`, `midiflt` and `midipass` and opens
`/dev/snd`. When the Rust part ends, for any reason, Go writes "off" into `midiflt` and `framebuf` at once
(`src/inside.go`), and Live has its buttons and its screen. The next Rust part gets `freed` in `hello` and
paints the lights of Live again. A panic in a thread of the screen ends the whole part, for the same reason.
Go asks the Rust part for a PIN and for the end of the list before a restart of Live (`/inside/pin`,
`/inside/release`). The plan: [the screen slice](../plans/2026-12-25-rust-screen-slice.md).

| Message | What Go does |
|---|---|
| `ask` with a socket | Answers one HTTP request from the part with its own routes, and with `/inside/update` and `/inside/update/install`, which nobody outside reaches |
| `turn` with `job`, `change`, `restart` or `recover`, `turn_over` | Says yes, or why not (`src/turns.go`). Before a yes to `restart` it gives MIDI and the screen back. When the process of the part is gone, its turn is free |
| `turn` with `job`, `change`, `restart`, `update`, `prepare` or `recover`, `turn_over` | Says yes, or why not (`src/turns.go`). `recover` is never refused, also beside another turn. Before a yes to `restart` it gives MIDI and the screen back. When the process of the part is gone, its turn is free |
| `newest` | Notes the plugins that Live loaded for the first time, for Safe start |
| `update` | Keeps it for the update bar: the version to offer, the progress, the error |
| `fetch` with a socket | Downloads (https only) into the socket, closes it, then says `fetched` with an error or `""`. The part closes its end to stop it. The part checks size and SHA-256 |

These messages are in [the plan](../plans/2026-12-24-rust-push-manager-plugins.md), "Interfaces". Go never
works in the goroutine that reads the link.

The Go side is `src/rustpart/`. The routes of each slice are in one table, `partRoutes` in `main.go`.

| File in `src/rustpart/` | Role |
|---|---|
| `rustpart.go` | Start, new start after an end, the state for `/api/status`, `Route`, `Ask` (a request from inside, for the PLUGINS tab), `TakeOver`. Exit code 3 of a part that never said `ready` means that the one before it still runs: it waits longer, this end does not count, the log has the first three and then one an hour, and a route without Go code says 503 at once |
| `link.go` | One run of the part: the control link, connections, opened files, turns, downloads, `/ping` when the part is silent |
| `proxy.go` | One request: private headers, time limits, 256 requests at once, bigger pieces for big answers (4 at most), sending an opened file. A body of up to 64 KiB that is there within 100 ms goes together with its request, a bigger one only when the part asks for it. Never sends a request twice, and never lets a 200 out that the part did not give: without a true answer it says 502 or 400, or closes the connection. Before a 502 it waits up to 1 s for the news that the part has ended, so that the text is right |
| `start_linux.go` | The program in memory (`go:embed`, `memfd`), socket pairs, descriptors |
| `goparts.go` | The file `go-parts` |
| `testpart/` | Plays the Rust part in the tests |

Its tests need Linux: build them with `GOOS=linux CGO_ENABLED=0 go test -c ./rustpart` and run the
file in a container, as root. `TestRealProgram` and `TestRealProgramRefuses` need amd64.

| File in `daemon/src/` | Role |
|---|---|
| `screen/mod.rs` | `Push`: start, end, the shared files, the threads. Locks: the surface first, then the list |
| `screen/surface.rs`, `home.rs`, `tabs.rs`, `hacks.rs`, `devview.rs` | Who has the screen: Live, Home, the list or an app. Home, its entries and favorites, an app's view in place of Push's device view |
| `screen/list/` | The list (Shadow UI) and a file for each tab. It draws 30 times a second, only while it is on the screen |
| `screen/midi.rs`, `decode.rs`, `lights.rs`, `remap.rs`, `power.rs` | MIDI in and out, the monitor, the lights and their restore, the mapping, the power button |
| `screen/osd.rs`, `stars.rs`, `hook.rs` | Messages and the PIN, the picture at the start, how long the hook runs |
| `screen/{surface,midi,display}_http.rs`, `stream.rs` | The routes `/api/surface*`, `/api/ui/tabs`, `/api/midi/*`, `/api/display/*` |
| `screen/ask.rs` | Asks our own router, or Go, for what the screens show |
| `query.rs` | Reads the query of an address as Go does, for all routes |
| `main.rs`, `web.rs` | Start and end, the server, `work` for blocking code, errors with status and text |
| `link.rs` | The control link to Go: settings, connections, opened files, the turn (Go says who may change something now), downloads that Go does for Rust |
| `run.rs` | Starts other programs. `Run`: a helper as user `ableton`, with limits for time and output, stopped at once when asked. `Script`: `/etc/init.d/push3`, with what a boot gives it (nice 0, no ignored signal, limits of init), because Live keeps it |
| `owner.rs` | What the plugin routes share: one change at a time here, then the turn of Go |
| `helpers.rs` | The Python helpers and the rack template (the same files as in Go, built in), and what `plugin_info.py` says |
| `live/mod.rs` | `/api/vst3`, and the one way to restart Live: `Live::restart` (work to do while Live is off, and after it), `Live::recover` for our start. `live/`, `plugins/`, `racks/` and `folders.rs` make one slice, `plugins` |
| `live/stack.rs` | One restart: marker, stop, wait until the old Live is gone, changes, start until a new Live stays. The rules are at the top of `src/vst3scan/guard.go`, for Go and Rust |
| `live/guard.rs` | The guard: this program again with `live-guard`, in a session of its own. It starts Live when Push Manager dies or hangs while Live is stopped |
| `live/look.rs` | Which processes are Live, by command line and start time. Kills only what was noted before the stop |
| `live/prefs.rs` | The switch for plugins in Live's `Preferences.cfg`: one byte, with a backup, safe over a power cut |
| `plugins/mod.rs` | `/api/plugins`: the routes, the one job on a thread of its own, the restart, and the start: open the store, fill empty places, `Live::recover` (first of all if Live is off), end helpers that were left over, empty `tmp/`. `GET` writes nothing and waits for no job |
| `plugins/job.rs`, `plugins/{install,add}.rs` | A job. Each thing it does leaves an `Undo`; an error, a stop or a panic runs them from last to first. A job is done or stopped, never both |
| `plugins/fetch.rs`, `plugins/upload.rs` | What comes from the net: a download (Go gets the bytes, Rust checks size and SHA-256) and the user's files. An upload holds no thread while it waits |
| `plugins/helper.rs` | `plugin_job.py`: how it is asked, and what of its answer is believed |
| `plugins/window.rs`, `plugins/window/` | A plugin's own window: PIN, session and tokens; `screen.rs` fetches Xvnc, `run.rs` starts and watches both programs, `pace.rs` limits their processor time, `awake.rs` keeps the Wi-Fi awake, `socket.rs` is the WebSocket. Go gives it the connection (`rustpart/socket.go`) and draws the PIN (`pluginwindow.go`) |
| `../window/` | Crate `plugin-window`, the program that loads the plugin: glibc, because plugins need it. `scripts/rust-program.sh` builds it first and `daemon/build.rs` puts it into the part. `src/plugin.rs` is its only file with `unsafe` |
| `plugins/store.rs`, `plugins/{state,disk,apply,bundles,packs,rows}.rs` | What we installed, `state.json`. Every change on the disk is one step of `disk.rs`. New files are synced one by one, never the whole disk. After a power cut before any step, the next start (`fill_empty`, `clean_up`) makes the old or the new state of it. Exceptions: of two bundles one can be in while the other still waits (the next restart of Live ends it), or a new plugin has only one of them; an update that still waited can be lost, then the plugin is what is in the plugin folder; of a job that was taking its work back a whole part can stay; and a bundle that is out already can be listed until the next restart. No file of the user changes in any of them. No step begins after Go has ended. `plugins/disk/cut.rs` cuts there in tests. `owner.lock` in the plugins folder: only one program changes it |
| `folders.rs` | `/api/live/plugin-folders`: the user's folders for plugins. Go still builds the tree for the screen from the same file |
| `update/mod.rs` | `/api/update/*`. `Updates::new` first ends an update that was cut off. `bar`, `install`, `result` are for a screen |
| `update/check.rs`, `update/sign.rs`, `update/layout.rs`, `update/settings.rs` | The daily look, the signature and the keys, the number of the service scripts, the two switches |
| `update/apply.rs`, `update/swap.rs` | Download, checks and trial run, then the renames. `ORDER` is the order; `pending.json` is written before each step |
| `update/finish.rs` | The helper after the swap, and the way back. Go's `main` becomes this program for it when the Rust part made the update (`-finish-in-rust`, `rustpart.Become`): same process, `-finish-update` stays in its command line |
| `safestart/` | `/api/safestart*`: the state, **Prepare for update** and the way back. `hook.rs`: does Push3 have the hook. The quiet start itself is still in Go, and so is the write of `newest-plugins` |
| `presets.rs` | `/api/presets*`: the scan, filters, favourites and tags |
| `script/` | `/api/live/*` but the plugin folders: the client of the Remote Script (`Script::call`), its files, the plugin tree |
| `live_log.rs` | Our line in Live's `Log.txt` |
| `origin.rs` | Refuses other web sites. Not used yet: Go's `origin.go` is in front |
| `whole.rs`, `clock.rs`, `short.rs`, `https.rs`, `semver.rs` | A file that is whole or old, dates, a short program with a time limit, https, versions |
| `racks/mod.rs` | `/api/pluginracks`: the switch, and one thread for the timer and all runs. Racks off: it sleeps without a wake-up. If a cut left racks there after the switch went off, they go once at the next start. On: every 3 s it compares the times of Live's database, its `-wal` file and the folders. Not during a quiet start, not in the first 30 s after power on. If Live's list cannot be read, it tries again after 10 s, then after twice as long, up to 640 s |
| `racks/sync.rs`, `racks/list.rs` | One run. New racks are written hidden, then the list `.pluginracks` with old and new names, then each rack gets its name, then old ones go: after a cut anywhere each rack of ours is on the list. A rack that the user saved leaves the list and is never touched |
| `racks/configs.rs` | `Default.appc` for each plugin, and `configs.json` with the hash of each file we wrote |
| `racks/params.rs`, `racks/render.rs` | Which parameters go on the encoders; the XML of a rack. The same results as Go: `testdata/recorded.json` comes from the Go code (`RECORD=1 go test ./pluginracks ./plugintree -run Recorded` in `src/`) |
| `racks/top.rs` | A folder that racks and folders are written in: no link is followed, a file is hidden until it is whole, and one that changed meanwhile stays: a file is swapped or moved out first and looked at again |
| `tmp.rs` | The folder `files-tmp`: one Rust part at a time (waits 2 s for the one before, else exit code 3 without a line in the log), emptied at the start. A wrong owner or mode is put right. Refused if it is no folder or a link |
| `rest.rs` | An answer before the whole body has come (403, 413, 507): lets Go read it before the connection closes |
| `files/place.rs` | The only way to a file of the user: checks the path and its links, then opens folder by folder without any link |
| `files/list.rs`, `files/change.rs` | `list`; `delete`, `copy`, `rename` |
| `files/transfer.rs`, `files/form.rs` | `download` and `upload`; reads the multipart form as it comes |
| `files/drives.rs` | Limits for work on drives, so that one that hangs cannot take all 24 threads: 3 for each drive, 12 for all. All file routes start their work through it. A request waits for its drive before it takes a thread, and holds no other drive while it waits. A file or folder that is dropped on the thread of the server is closed on another thread (`Opened`), because closing can hang too |
| `files/shelf.rs`, `files/steps.rs` | Where new files lie until they are whole, and what is saved before the answer. Writing in steps, 1 GiB free, one writer for each disk. `steps/way.rs`: the disk of `/data`, where Live records. New files and folders are synced one by one there, in groups of 64. `steps/range.rs`: `sync_file_range`, the only `unsafe` of this program |
| `files/zip.rs`, `files/zip/sound.rs` | Writes a ZIP while it reads. Looks at each block of 256 KB first: leaves it as it is, packs it with our own small packer for sound, or with `miniz_oxide` |
| `system.rs`, `system/` | `roots`, `stats`, `unmount`, USB input with a time limit for `modprobe` |
| `picture.rs` | `screenshot` and `mirror`. No work without a viewer |
| `tests.rs`, `tests/go.rs`, `tests/part.rs` | The tests. They play Go. `Part` in `part.rs`: an `App` and an `Owner` for a test of one module, with the end of Go to play with |

`make rust` (Docker) builds it into `src/rustpart/program`. This file is committed, together with the
hashes of its sources and of itself in `program.sources`. Run `make rust` and commit both after a
change of `daemon/`, of the crates that it uses, of the Python helpers, of the rack template
(`core/livedevice/templates/vst3-instrument.adg.xml`), of `scripts/rust-program.sh`, or of the root `Cargo.toml`
and `Cargo.lock`. Then run `make` and commit `push-manager` too. `make` alone needs no Rust and no Docker.

`make test-rust` (Docker) runs its tests four times: as they are, those of restarts and
scripts on the processor of this computer (Rosetta on a Mac can freeze a program there), with a real mount (`SYS_ADMIN`), and with
FAT and ext4 images that are pulled out in the middle (`--privileged`, because of the loop devices). How the whole
program is tested, Go against Rust, is in `hacks/push-manager/test/README.md`.

### The live link

A window of a plugin in the web page is a second copy of the plugin. `plugin-link`
(`crates/plugin-link/`) joins it to the one in Live.

- Live loads our bundle in place of the plugin. Ours loads the real one and passes everything on:
  class IDs, names, buses, state. The sound does not go through us: Live gets the plugin's
  own audio object. Live gets no window.
- For each device in Live, a thread waits at a socket: `link-PID-NO.sock` in
  `/tmp/push-link/<hash of the bundle's name>/` (`links::sockets`). It uses no processor time while no
  window is open. Its messages are listed at the top of `src/wire.rs`.
- A knob in the window goes through Live's own `beginEdit`, `performEdit` and `endEdit`. If
  the window dies, we end the open edits.
- After a whole state (a preset), the controller gets the plugin's state again after 60, 250, 1000
  and 3000 ms, until its values are new and stay the same. Then Live reads them (`restartComponent`). The
  reason: Surge XT takes a state in only at a later audio block, and before that it shows
  the old values. If the device is off in Live for longer than that, the knobs stay old until the next
  change.
- If Live loads another state (a preset, undo, a Set) while a window is open, the window gets the
  plugin's state as a new `S`, after 60 ms. If the state changes after that (up to 3 s), it gets it again.
- If Live deletes a device while our call into Live hangs, Live waits 3 seconds at most. The plugin's
  file stays loaded until that call has ended.
- A host may load us more than once: only the last `ModuleExit` closes the plugin.
- The window sends nothing before the user has pressed a button or a key, and again after each state from
  Live (`Gate` in `window/src/window.rs`). A plugin also reports its knobs when it takes a state in,
  and that would turn knobs back in Live or end their automation. A knob that is held then is let go
  in Live: press it again.
- **Known limit:** a C++ exception that a plugin throws in a call from our own thread ends Live. That
  thread runs only what a window asks for. In calls from Live, an exception goes on to Live, as without us.

`daemon/src/plugins/links.rs` puts it in and takes it out:

| Place | What |
|---|---|
| `/data/.vst3/X.vst3` | What Live loads: the plugin, or ours |
| `/data/.vst3-linked/X.vst3` | Ours, ready to go in. Or the plugin, while ours is in |
| `/data/.vst3-linked/X.vst3.new` | A newer one of ours, until the next restart of Live |
| `/data/push-hack/plugins/links.json` | `off`: installed by us, turned off. `on`: copied by hand, turned on. `asked`: turned since the last restart of Live |

The link is on for each plugin in `state.json` that is not in `off`, but never by itself for a bundle with
`livedevice.json`. An older `links.json` had only `on`, for all: names of installed plugins there go at the next save.
`Store::links_ready` makes our bundles while Live runs: after a restart, when Push Manager starts, and right before Live
stops. For a plugin in `staged/` it makes them for the version that comes, so one restart brings both. Trouble with that
goes to the log, and the plugin goes in without the link. The page asks for a restart only for a switch in `asked`.
The check of an install loads the plugin a second time through a link in the job's folder (`Work::check_link`). If only that
fails, the plugin goes to `off`.

`Store::set_link` turns a switch and makes our bundle, while Live runs. At the next restart of
Live, the two bundles change places in one step of the disk, so a power cut leaves
the one or the other. An update or a removal of the plugin takes ours out first.

Our program is built into the part in Rust (`daemon/src/plugins/plugin-link.so`, committed), so every
install, release and update has it. After a change of `crates/plugin-link`, run
`make -C hacks/push-manager plugin-link rust`, and commit `plugin-link.sources` too: with it,
`program-sources.sh check` sees an old one.

If the program that `link.txt` names is not in the plugin's bundle (a version copied by hand, with another
name), ours stays out at that restart.

`uninstall.sh --purge` takes away what is in `originals.json`, with the same rule as `take_away` in `originals.rs`
(`lib/originals-out.sh`).

`uninstall.sh` stops Live and puts the plugins back before it removes anything (`lib/links-out.sh`,
tested by `scripts/test/links_test.sh`). The shell has no exchange in one step, so it moves ours
out and then the plugin in. After a power cut between the two, run it again. If you copied
another version of the plugin over ours, both stay.

A Windows plugin works in the same way: yabridge's loader is then the plugin behind the link, and it finds
the Windows file beside itself, in `.vst3-linked`. Our bundle has a copy of `Contents/push-hack-windows`,
the mark of a Windows plugin, but no `x86_64-win`.

The part in Go does not know the link: it treats
the bundle as changed by the user, and leaves it alone.

## Windows plugins

Live on the Push loads a Windows plugin through yabridge, which runs it in Wine. Push Manager makes one
bundle that holds all of it (`daemon/src/plugins/windows.rs`):

| In `X.vst3/Contents/` | What |
|---|---|
| `x86_64-win/X.vst3` | The maker's plugin. The rest of the maker's bundle is beside it |
| `x86_64-linux/X.so` | A copy of yabridge's loader. Live loads this |
| `push-hack-windows` | An empty file. A bundle is a Windows plugin of ours if it has this |

From there on it is a bundle like all others: checked, copied, put in place, updated and removed by the
same code. An installer runs first, and gives a folder with `vst3/` and `files/`. The code for Wine is
behind the trait `Windows` in `daemon/src/winplugins/`, see [Wine and yabridge](#wine-and-yabridge).

The check of a plugin before it goes in loads the bundle through yabridge, and that starts Wine.
So for these bundles the helpers run through `run_beside`, as Wine's own programs do: only the
helper itself is killed, and Wine's server gets nice 0, because plugins in Live can use it.

The switch is in `/data/push-hack/plugins/windows.json` (`windows_on`, `windows_delete`), not in
`state.json`. A missing or damaged file means off.

- **Off:** while Live is stopped, Windows bundles go from `/data/.vst3/` to `plugins/staged/`, phase
  `staged`. The state is saved first, with both places, so a power cut leaves the bundle in one of them and
  the next restart goes on. A bundle that the user changed stays.
- **On again:** they come back as every staged plugin does. While Wine is damaged, none goes in.
- **Edit live:** before a Windows plugin goes to `staged/`, our bundle of the link goes out from in front of
  it (`links_out`). The switch of the link stays, so the link is back in when the plugin is.
- **Open window:** Wine is not deleted while the window of a Windows plugin is open. Delete then says so.
  It also deletes the window's own Wine folder, `plugin-window/run/wine/`, and `settings.json`.
- **Settings:** what a plugin stores in the registry of its window waits in `windows-plugins/settings.json`.
  A restart puts it into Live's registry (`Store::give_settings`) after the plugins, before Live starts.
- **Delete:** after a restart, with Live back, `tidy` deletes the staged Windows plugins and their recipe
  presets, then Wine. Never while one of our Windows bundles is in `/data/.vst3/`, or while a program still
  uses Wine (it waits 30 s for that). If it fails, the next
  restart tries again.

The part in Go has no Windows plugins. It leaves the bundles where they are, and removes one only when the
user asks for it.

### How plugins are installed

The Rust part does this work (`daemon/src/plugins/`, `live/`, `racks/`, see "The part in Rust").
Go's code does the same when it is the owner: when `go-parts` says so, or when the Rust part has
failed. Both keep the same files in the same form, and the rules below are for both. The names of
files and types here are those of Go; the table of `daemon/src/` has the ones of Rust. One thing
is only in Go: the download itself (https). Rust gets the bytes, writes them and checks them.

In Go, the package `plugins` (type `Store`) does all of it. For a recipe it downloads,
unpacks, checks the plugin, puts it in place, then converts, tries and adds each preset
set. For the user's own files (`add.go`) it does the same without a download.

| File in `src/plugins/` | Role |
|---|---|
| `recipes.json`, `recipes.go` | The plugins we can install. See [plugin-recipes.md](plugin-recipes.md) |
| `install.go`, `add.go`, `job.go` | The two jobs, their limits and their notes. A job that fails or is stopped takes back what it did |
| `fetch.go`, `helper.go` | Downloads (https, size, SHA-256) and the Python helpers. `Get` is the download alone, also for the Rust part |
| `owner.go` | The lock `owner.lock`: one program works with the plugins. Who takes it must keep `release`, or the garbage collector closes the file and the lock is free |
| `bundles.go`, `packs.go`, `disk.go` | Put a plugin or a preset set in place. File access that does not follow links |
| `apply.go` | What happens to plugins while Live is stopped, and after a power cut |
| `state.go`, `rows.go` | The state file, and the list for the page |

- **Helpers.** They read untrusted files and load plugins, so they run as user
  `ableton`, at nice 19, in their own process group, with a time limit: 5 minutes for
  each command and 20 seconds for the check of a plugin. A helper also ends itself 10
  seconds after that limit (`PUSH_HACK_LIMIT`), if push-manager died and cannot stop it.
  push-manager writes them to `helper/` before it uses them. `plugin_job.py try` loads
  the presets in a process of its own and starts a new one after a crash, so a preset
  that crashes the plugin is only left out.
- **State first.** Push Manager writes to the state file what it is going to do, and then
  does it. After a power cut the next start finishes the work or takes it back. A file is
  removed only if the state lists it and its SHA-256 is the same.
- **Shared presets.** A preset that is in the User Library already is only counted
  (`same`). If the file belongs to another set of ours, the new set also keeps its path
  (`shares`). When the other set is removed, the file goes to the set that counts on it:
  this is saved first, and only then the other files are deleted. A file that is in no
  set is the user's.
- **One read of the User Library per job.** The digests of all presets are read once and
  updated with each set that the job adds.
- **Never in Live's way.** A new plugin goes straight to `/data/.vst3`. If something is
  there already, the new one waits in `staged/`. It is swapped in with a rename while Live
  is stopped. All hashing for a plugin is done before its first rename. This part has 20
  seconds; what is left waits for the next **Restart Live**. No bundle moves later than 60
  seconds after the old Live is gone. Slow deletes come after Live's start.
- **The restart.** `vst3scan.Ctl` is the only code that stops and starts Live for plugins
  and for the scanning switch. What the script says does not count, only what runs: Live,
  the Push app and their launcher, by their exact command lines. Before the stop, their
  numbers and start times are written down, also those of the programs in `/opt/push3/` below
  them. After it, nothing goes on until the three are gone. After 30 seconds the ones that are
  left get a `kill -9`, the launcher first, because it would start Live again. If one is there
  after 10 more seconds, no plugin changes, and the page says so. When the three are gone, what
  is left of those other programs (for example `Ableton Index`) is ended too, but nobody waits
  for it. Other programs that Live started, such as wineserver, are never ended by us. Then
  come 5 seconds of pause, the plugins and the start. The start always runs, also after an
  error, and is tried 3 times. It is done when a new Live is there and still there 3
  seconds later. If only its launcher is there, it waits for Live, 60 seconds at most. If
  Live comes even later, the message goes away the next time the page asks. Each run of the
  script has 30 seconds.
- **Live starts as at a boot.** push-manager runs at nice 19 and with one signal ignored, and
  a program inherits both from the one that starts it. So the script gets nice 0, default
  signals, the limits of init, umask 022, the folder `/`, a session of its own and the
  environment of the boot (`boot.go`).
- **Not during an update.** A Push Hack update restarts push-manager. So it does not start
  while a plugin job or a restart of Live runs, and no job starts during an update.
- **The marker.** `vst3scan` writes the file `live-stopped` before it stops Live, and
  removes it when Live runs. The first line is the boot id
  (`/proc/sys/kernel/random/boot_id`), then comes one line for each old process. After
  another boot the same numbers can belong to other programs. So a marker with another boot
  id, or with none, says only "Live was stopped", and nothing is ended because of it. Before
  each `kill -9`, the number, the start time and the command line must be the ones that were
  written down. If the marker cannot be written, or there is no boot id, Live is not stopped.
- **The guard.** Nothing starts a dead push-manager again by itself. So before the stop,
  push-manager starts itself a second time as a guard (`pm-live`, from its own running program and
  not from the file, so an update of the file does not matter). If Rust is the owner, the guard is a
  second process of the Rust part. No guard: Live is not stopped. The guard holds a
  lock (`flock`) on the marker and listens on a pipe. push-manager tells it the number of
  each `push3` script before the script may run, and `done` at the end. If the pipe closes
  (push-manager died), or nothing comes for 180 seconds (it hangs), the guard waits until
  the last script is gone, 30 seconds at most, and then does the same steps as above.
  From then on it gives no more permission, so there are never two starts at the same time.
  When the system goes down, it starts nothing. If the guard dies, push-manager goes on
  alone. All rules: top of `vst3scan/guard.go`.
- **The next start of push-manager.** `Ctl.Recover` finds the marker, waits until the guard
  is gone and the old Live too, waits 5 seconds, and starts Live if it does not run. This
  comes before all other work on plugins. If the old launcher and any Live still run after 30
  seconds, Live was never stopped, and nothing is ended. If only its launcher is gone, a stop
  had begun, and `Recover` finishes it. Before it decides, it ends a `push3 stop` that still
  hangs: that would end Live later. A plugin whose place was empty then shows after one more
  restart of Live. If the marker is from before the boot, and the boot was less than 90
  seconds ago, the order is the other way round, because the system starts Live itself: first
  the plugins, then `Recover` waits for Live.
- **The scan flag.** Live saves `Preferences.cfg` while it runs. So the file is checked
  before the stop, and read again when Live is stopped. Only that content gets the new flag.

```
/data/push-hack/plugins/
├── state.json      the plugins and preset sets we installed, with the hash of each
├── live-stopped    only there while we have Live stopped
├── helper/         the Python helpers, written from the binary
├── owner.lock      empty. Who works with the plugins holds a lock on it
├── staged/         plugins that wait for the next Restart Live
├── replaced/       the user's own copies that Manage replaced; never deleted by us
└── tmp/            work folders of jobs and uploads (job-*, upload-*), and old plugins
                    until Live is back (trash-*)
```

**File ownership:** push-manager runs as root and chowns every file it
creates to match its parent directory's owner. This keeps ownership at
`ableton:users`.

**USB drives:** these auto-mount to `/run/media/<label>-<device>`. After a
`syscall.Unmount`, push-manager deletes `/tmp/.automount-<name>` so the drive
can re-mount after a replug.

### Wine and yabridge

Windows plugins need Wine and yabridge. The Rust module `daemon/src/winplugins/` puts them on the
Push and runs the installers of plugins. The switch and the plugins themselves belong to
`daemon/src/plugins/`, which knows only the trait `Windows`.

```
/data/push-hack/windows-plugins/
  runtime/    Wine 9.21, libunwind and our yabridge. Can be replaced. Belongs to root
  prefix/     Wine's Windows drive: settings and licenses of the plugins. Belongs to ableton
  parts/      optional: packages that you put there by hand
/data/.local/share/yabridge -> runtime/yabridge
```

**Turn on** (`host.rs`), also to repair:

1. It stops if another yabridge is at the place of the link, if less than 3 GB are free, or if this
   build has no address for our yabridge.
2. It downloads four packages of Wine and Ubuntu and our yabridge ([bridge/README.md](../bridge/README.md)),
   220 MB. Size and SHA-256 of each are in the code. A file in `parts/` with the right name, size
   and SHA-256 is not downloaded.
3. It unpacks them into `runtime.new`. Programs get the loader path of the Push,
   because the Push has no `/lib64`.
4. It makes the Windows drive in `prefix.new`, or brings the one that is there up to date. The first
   start of Wine has no screen. All later programs need one, and a Wine server that was started
   without a screen gives none. So it waits until Wine has ended (`wineserver -w`) before it uses
   the screen.
5. It writes all of it to the disk, in groups of 64 files with one sync each. Then the new folders get
   their names. An error or a power cut before that leaves the old state.

Wine makes links from `Documents`, `Desktop` and others to `/data`. Push Manager replaces them
with real folders. Without this, an installer would write into the user's own folder. A link that you put
there, to another place, stays.

User `ableton` can change the Windows drive and `/data/.local`, and Push Manager is root. So it goes
through no link there.

**Programs of Wine** (`run.rs`) run as user `ableton`, nice 19, in a process group of their own, with a time
limit. Plugins in Live use the same Wine server. So Push Manager never ends the server, and never kills
the group. After a run it looks for processes with its mark (`PUSH_HACK_JOB`) and kills only the
programs that the installer brought. Wine's own programs from that run stay, with nice 0.
Only a drive that is not finished (`prefix.new`) has nobody else: after **Cancel** or an error all its programs end.

At its start, Push Manager ends the installers of one that died, and deletes `runtime.new` and
`prefix.new`, in small steps. If Wine and its drive are whole, **Turn on** only sets the switch.

`yabridge-host.exe` is a start script. Push Manager writes it. All its variables are in the script, and it
writes no log, so no other file can be missing.

**Installers** (`installer.rs`): Inno Setup, NSIS and `.msi` (through Wine's `msiexec`) run without
questions first. Limit: 180 s. All other programs, and those whose silent run fails, takes too long or
brings no VST3 plugin, are shown to the user (`plugins/window/setup.rs`):

- The job waits. The page has **Open it** while `GET /api/plugins` has `job.setup`. That opens
  a window with the name `:setup`, with the same PIN, cookie, Xvnc and WebSocket as a plugin's window.
- Then the job runs the installer on that screen, in Live's Wine folder, on a Wine desktop of its own
  (`explorer /desktop=push-setup,1024x768`). So it never uses Live's `DISPLAY`. `plugin-window --watch` only
  gives new windows the keys.
- Before that, `cmd /c ver` starts on `DISPLAY=:0`. The first program starts Wine's server, and all later
  ones use the screen of that server's desktop. Without this it could be the installer's screen, which goes away
  while a plugin in Live still needs one.
- Nothing waits for it. Go has the turn back (`Owner::lend`), so **Prepare for update** and an update of Push
  Hack work. A restart of Live ends the installer first (`Owner::clear_the_way`). Then the job asks Go for its
  turn again.
- The installer and its window end together: when it has ended, with **Done**, with **Cancel**, after 15 minutes
  without use, above 800 MB, or with less than 1.5 GB free on `/data` (this one holds for a silent run too). Only the programs of the job are ended. The pace (`pace.rs`) holds only
  the screen's programs, not the installer: it has nice 19, and Wine's server could wait for it.

After any run: new `.vst3` files and folders move out of the Windows drive. New files in `ProgramData` and
`users` are copied (2 GB and 20,000 files at most). It follows no links.
If there is no VST3 plugin, the page names the new VST2, AAX and CLAP plugins.
After an error or **Cancel**, only the new `.vst3` files go: what else the installer wrote stays on the drive, and
the page says so. Services and autostart entries of an installer are not looked for: Wine can start them
with its next server.

**Priority** (`priority.rs`): Live's limit for realtime priority is 0. `watch` raises it to 60, and the
limit for locked memory to 256 MB, soon after each start of Live. The plugins' processes get
the same limits.

## Push Display (`hacks/push-display/`)

An LD_PRELOAD hook — a C shared library injected into the Push3 process only
(it checks that `/proc/self/comm` equals `Push3`). It intercepts
`libusb_bulk_transfer` for display overlay and takeover, and
`snd_seq_event_input` for MIDI neutralization. It has an 8s boot grace window
before it activates. `make splash` regenerates `src/splash_data.h`.

For the shared-memory layout and display geometry, see
[api-reference.md](api-reference.md).

### Safe start

The hook is loaded only when a check says so. The parts:

| Part | Role |
|---|---|
| `hacks/push-display/start-guard` | Shell. Runs from `/etc/init.d/push3` before each start of the Push app. Prints the hook's path, or nothing |
| `hacks/push-display/guard-watch` | Shell. Watches Live and the Push app for 10 minutes. Healthy start or crash loop |
| `hacks/push-display/known-os` | AbletonOS versions that were tested |
| `hacks/push-display/service.initd` | Puts the line in `push3`, takes it out, restarts the Push app once |
| `push-display/guard/` on the Push | Plain text state files |
| push-manager `src/safestart/` | Reads the state. **Prepare for update** and the way back. Quiet start |
| push-catalog | Keeps `enabled-hacks`. `-suspend`, `-resume` and `-repair` |

Nothing here restarts Live by itself. Every error leads to a start without the
hook. State files and open questions: [push3-internals.md](push3-internals.md),
"Safe start". Design: [the plan](../plans/2026-12-23-own-release-and-safe-start-design.md).

PushHack (the shared MIDI Remote Script, `remote-script/PushHack/`) gives every
hack one way into Live: JSON lines over `127.0.0.1:7704` and `/tmp/push-hack.sock`.
It replaces `PushHackBrowser` and `PushHackArrangement`; their old protocols were removed in script 0.4.0. Protocol, namespaces and topics: [pushhack-remote-script.md](pushhack-remote-script.md). Design and decisions:
[plans/2026-10-27-pushhack-shared-remote-script.md](../plans/2026-10-27-pushhack-shared-remote-script.md).
`install.sh` and the Push Hack update put it in Live's User Library; the user
selects it once in a control-surface slot. The old Browser Bridge hack
([federico-pepe/push-hack-browser-bridge](https://github.com/federico-pepe/push-hack-browser-bridge))
is retired: it is no longer in [catalog/catalog.json](../catalog/catalog.json).

## Push Hack Catalog (`hacks/push-catalog/`)

A Go binary with no runtime dependencies, on port 7702. It is an on-device
installer for community hacks: browse and install from a phone, with no SSH
or build toolchain needed. It does almost nothing itself — it serves one page
and shells out to an embedded `push-catalog.sh` for every action, so the
install logic has exactly one home (`go:embed`).

**Model:** Push Hack Catalog hosts no binaries. `catalog/catalog.json` (in
this repo) is an index of pointers — each entry names a hack's own
`github_repo`. That repo publishes its own GitHub Releases and keeps a
`release.json` at its root. The daemon fetches that file live on every
install, and on every `/api/catalog` listing (to read each entry's live
`version` and `released_at`), downloads the release tarball it points to, and
extracts it — the tarball's own `hack.json` plus binary — straight into
`/data/push-hack/hacks/<id>/`. There is no sha256 pin and no signing: the
trust boundary is "this repo is on GitHub, and its catalog entry was
PR-reviewed once." See `catalog/ARCHITECTURE.md` for the full model and
`catalog/PUBLISHING.md` for how a hack author publishes into it.

| File | Role |
|------|------|
| `push-catalog.sh` (embedded into the binary through `make embed`) | Holds all the logic. `q()`/`rq()` are python3-only JSON readers, with no `jq` dependency (matching the framework installer's own choice). `q`'s `catalog` operation passes through `github_repo` (who maintains the hack, shown in the web cards and the Shadow UI breadcrumb) and fetches each hack's live `release.json` through `urllib` to add `version` and `released_at` to the listing, falling back to `null` per entry rather than failing the whole listing. Given an optional `hacks_dir` argument, it also reads that hack's locally installed `hack.json` for `installed_version` (it sets `update_available` when this differs from the live `version`), `port`, and `web_ui` (so the web UI can render an "Open" link) — `cmd_catalog` always passes `$PUSH_HACK_DIR/hacks`. `fetch_release()` pulls a hack's `release.json` from `raw.githubusercontent.com`, or from a `release_url` override for local or dev entries. `cmd_install` fetches the release, downloads the tarball, runs `tar -xzf` into `hacks/`, reads the extracted `hack.json`, and calls `install_service` — this is also how an update applies, through the same command, with no separate code path. `cmd_remove` removes a hack. `--self-test` runs offline: it checks catalog parsing, the catalog-enrichment operation (including `installed_version`/`update_available`), and a checked-in `testdata/fixture-hack.tar.gz` that exercises the fetch/extract path — all through `file://` overrides, with no real network access and no touch to `/etc/init.d`. |
| `src/main.go` | The HTTP server. See [api-reference.md](api-reference.md) for its routes. `GET /api/installed` returns `[{id, enabled}]`, where `enabled` reads the init.d service's actual running state (through `status`'s printed text, since its exit code is always 0). A hack id is validated against `^[a-z0-9][a-z0-9-]{0,63}$` before it ever reaches the shell. |
| `src/origin.go` | The check around all routes: a page of another web site cannot change anything (403). Same rule as in Push Manager. |
| `src/index.html` | A single-file, responsive web UI. Catalog cards sit in a 3-column grid that collapses to fewer columns on narrow or phone widths, through CSS grid `auto-fill`. Each card shows the hack's name, description, author, the `github_repo` it installs from (linked to `homepage`), live version, last-updated date, and `requires` tags. An installed hack that declares `web_ui` in its `hack.json` gets an "Open" link straight to that hack's own UI (`installed_port` and `web_ui` are read off the installed copy by `push-catalog.sh`'s `catalog` operation, alongside `installed_version`). Install, Update, and Remove buttons (Update shows, with an "update available" tag, when `update_available` is true) open a popup modal that shows the shell output live, instead of a persistent log pane. |

## On Push (deployed layout)

```
/data/push-hack/
├── hacks/push-manager/   push-manager binary + hack.json
├── hacks/push-display/   push_hook.so, framebuf shm, midiflt shm, start-guard, guard-watch,
│                         known-os, guard/ (state of the start check)
├── enabled-hacks         catalog hacks that are on, one id per line
├── half-installed        only while Push Catalog in Rust (not shipped yet) replaces files of a hack,
│                         or after that was cut: ids of these hacks, one per line
├── plugins/              state, helpers and waiting plugins of the Plugins page (see
│                         "How plugins are installed")
├── plugin-folders.json   optional: folders for the PLUGINS tab and the web Browser
├── update/               settings.json, release-state.json, last_result.json (and pending.json,
│                         staging/ only while an update runs)
└── logs/                 push-manager.log, push-hook.log, update.log
```

## Push 3 — key facts

- **OS:** AbletonOS, kernel 5.15.48 real-time, x86_64 Intel.
- **Init:** sysvinit runlevel 5, not systemd.
- **SSH:** `ableton@push.local` for normal use, `root@push.local` for service
  install. There is no sudo.
- **Writable:** `/data` (ext4, 201GB). User content lives at
  `/data/Music/Ableton/`.
- **Read-only:** `/opt`. Never write there.
- **MIDI routing:** ALSA seq, not libusb. Subscribe to "Ableton Push 3 Live
  Port" (usually client 16:0, auto-detected by name). The `CREATE_PORT` ioctl
  requires `portInfo[addr.client] = ownClientID`, or the kernel returns
  `EPERM`. MIDI blocking works through a hook on `snd_seq_event_input`, which
  sets the event type to `NONE` when `midiflt->enabled` is true.
- **USB drives:** auto-mount to `/run/media/<label>-<device>`.
  `usb-storage` is a kernel built-in.
- **Button map:** see `docs/push3-button-map.md`. Every button reports on CC
  channel 0, with 127 for press and 0 for release. The pad grid uses Notes
  36-99.
- **LED colors:** see `docs/push3-led-colors.md`, a 128-entry palette. The
  same index applies to a pad's Note velocity and a button's CC value.
  `core/push3/colors.go`'s `NamedColors` table was wrong for every entry
  until 2026-08-18 — it claimed a Push-2-derived even/odd split that does not
  hold for Push 3 (each of the 128 raw velocities is its own distinct
  color). The fix rebuilt the table from that doc's SysEx-queried data; see
  that file's header comment for the full story. Trust that doc over any
  claim `colors.go` makes about its own source.
