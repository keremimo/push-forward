# Architecture

This document describes the internal structure of `push-hack`: the deploy
framework, the hack layout convention, the shared crates, and each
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
plain `KEY="value"` lines: `NAME`, `SPLASH` (the text at power on), `SLUG`, `REPO`, `UPDATE_URL`,
`CATALOG_URL`, `HOME_URL`, `HELP_URL`, `BRIDGE_URL`. An empty `UPDATE_URL` means: this build never asks for
updates, and the installer app does not either. Its page asks that address (`askForNews` in `installer/window/ui/app.js`),
and `newer_in` in `src/main.rs` decides. The page may reach only the servers in `csp` in `tauri.conf.json`: the build stops
if the one of `UPDATE_URL` is not there. An empty `REPO` means: we have no repo at GitHub yet. An empty
`BRIDGE_URL` means: Windows plugins cannot be turned on, except with the file in
`parts/` (see "Wine and yabridge").

- The Makefile of push-manager stamps them into the program (package `brand`).
  The one of push-catalog stamps the name.
- `install.sh` writes `CATALOG_URL` into the `hack.json` of push-catalog.
- `lib/common.sh` and `scripts/package-release.sh` source the file.

The folder `/data/push-hack` and the service names do not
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

## Shared Rust crates (`crates/`)

Push Manager was a Go program and is a Rust program now. Its base is a few small
crates. `hacks/push-manager/daemon/` uses `push-draw`, `push-midi`, `push-rack`, `push-screen` and
`push-shm` (see "The Rust program" below). Add-ons in Rust use `push-app`, `push-draw`,
`push-midi` and, for devices in Live, `push-device`.

Until 2026-12 the shared code was `core/`, in Go. It is in git before the commit that removed it. Community
hacks in Go get it from the original project ([contract.md](contract.md)).

| Crate | Contents | In place of, in `core` |
|---|---|---|
| `push-draw` | Draws the screen: `Canvas`, `text`, `widgets`, `palette`, `layout`, and the pixel formats (`encode`, `decode`, `to_wire`). Same pixels as Go. No `unsafe`, no new memory while it draws. Also `strip`: the file with the picture of a plugin's window, for the window program that writes it and for those that read it | `gfx`, colors of `push3`, `display/codec.go` |
| `push-midi` | The ALSA sequencer with our own system calls: list of ports, sending (`Out`; a device that no other program uses needs `Out::connect` first), one loop for all listeners (`listen`), one pad as a pointing stick with three pads as the buttons of a mouse (`stick`: pad messages in, moves, buttons and steps of the wheel out, no clock and no device in it), and 16 pads as a touchpad (`touchpad`, the same way; nothing uses it now). A mouse on the USB port (`mouse`): it is found in `/proc/bus/input/devices`, held alone, and read from `/dev/input` as moves, buttons and steps of the wheel. How both work: [stick-and-mouse.md](stick-and-mouse.md). Nothing opens `/dev/snd` or a mouse before 30 s of uptime: `Out::open`, `listen` and `mouse::listen` want a value that only `wait_settled` gives | `alsaseq` |
| `push-map` | Numbers and names of the controls of Push 2 and Push 3, and what differs between them (`Model`). No system calls, so it builds on macOS and Windows too: it is made for the desktop app `push-forward-tethered` as well. `push-midi` gives its numbers on as `push_midi::buttons`. No `unsafe` | buttons and encoders of `push3` |
| `push-app` | For add-ons, not for Push Manager: the threads and the loop (`run`), the session with Home, the line to the Remote Script, the settings, a web page, the messages of [harmony-sync.md](harmony-sync.md), and a plugin's own window (`window`) ([README](../crates/push-app/README.md)). No `unsafe` | `pmclient`, `httpx`, `sse`, `hackcfg`, `harmony` |
| `push-device` | For add-ons: their instruments and effects as devices in Live ([README](../crates/push-device/README.md), [live-devices.md](live-devices.md)). `plugin/` is the VST3 plugin that Live loads (C++), built into the add-on. `unsafe` only in `sys.rs` | `livedevice` |
| `push-rack` | The rack for a plugin in Push's browser. Push Manager and `push-device` use it | |
| `push-screen` | The files shared with the screen hook: `Screen` (`framebuf`), `Watch` (`framebuf`, only for reading), `Mirror` (`mirror`), `Filter` (`midiflt` and `midipass`, with `Pass` and its pad `Region`), `Lights` (`lights`, only for reading). And `Usb`: the screen of the Push 3 while Push3 is stopped, or of a Push 2 on the USB-A port | `display/{shm,mirror,usb}.go`, the mapping code of Push Manager |
| `push-shm` | The layout of the shared files. The hook uses it too | |
| none | The audio bus has no part here ([audio-bus.md](audio-bus.md)) | `audiobus`, `alsapcm` |
| `plugin-link` | A VST3 that Live loads in front of a real plugin. See "The live link" below | |
| `web-view` | Not in the workspace: a library for Windows, for plugins whose window is a web page. See "Windows that are a web page" below | |
| `compare` | Not a crate: the recordings of what the Go code did ([README](../crates/compare/README.md)) | |

How `push-screen` works:

- `ensure` connects, with at most one try in 5 s. `recheck` runs on a slow timer.
  If Push Display was installed anew, it takes the new file and drops the old
  one. If `recheck` says true, the caller gives the screen and the buttons back to
  Live: the new Push app does not know about us.
- `Screen::watch` gives a `Watch`. It maps `framebuf` read-only and has no method that
  writes, so the compiler keeps the rule "one program draws". `read_whole` compares
  both halves of the file, and tries again up to 10 times if a frame is just being
  written.
- `framebuf`, `mirror` and `lights` are made by the hook only. `midiflt` and `midipass` are
  made here if they are missing, with real disk space, mode 0666 and the owner of
  the folder. They are never made shorter.
- A file that is missing, too short or not ready counts as not connected. The size
  is looked at before each use, because a touch behind the end of a mapped file
  ends the program (SIGBUS).
- `Filter::set` writes "on" and the pass lists in one step. `recheck` cannot change the
  files in between. A new `midiflt` starts off, and the old one is switched
  off before it is given up. If only `midipass` is new, it gets the last list. If
  `midipass` cannot be made, each `recheck` tries again.
- `Pass::region` names pads that stay ours while Live gets the other pads (layout and rules:
  `hacks/push-display/README.md`, `midipass`). `Filter` writes the bytes in an order in which the
  pads are, after each byte, as before or as after the change (`stores` in `filter.rs`): `pads`
  first when Live gets all pads, last when they are taken from it, and the numbers of a region
  before its mark. It never writes the same region twice. Set a region only if the loaded hook
  knows regions.
- If Push3 starts again on the same files (for example after a crash), `recheck` is
  false. The hook gives the screen to Live, but the filter stays on, so Live gets no
  buttons. `Screen::restarted` says true once. The caller must then give the screen and
  the buttons back to Live, as after `recheck`. Ask on the same timer, and write a frame
  before you take the buttons: without a frame a restart cannot be seen. A true
  `Screen::recheck` clears this answer, so `recheck() || restarted()` on a `Screen`
  says one event only once.
- `Lights::read` gives all lights as Push3 wants them. It gives nothing if the Push3 that wrote the file does
  not run any more: then the hook is older, or there is none. Call it after `Filter::set(false, ..)`. The hook
  notes a light first and then looks at the filter, so no light is missed.
- Only one program may draw, through one `Screen`: frames from a second one can hide a
  restart of Push3.
- `midiflt` and `midipass` are never opened through a link. The folder belongs to user
  `ableton`, and Push Manager runs as root.
- `unsafe` is only in `src/map.rs` (the mapping) and `src/usbfs.rs` (the USB calls),
  and in the test that counts memory. No reference ever points into a mapping.

## Push Manager (`hacks/push-manager/`)

One Rust program (`daemon/`, static) that runs as two processes, on port 7701. See
`hacks/push-manager/README.md` for the full API and
[api-reference.md](api-reference.md) for its routes.

The web page is `src/ui/`, and the Python helpers and `recipes.json` in `src/plugins/` and `src/pluginracks/`
are built into the program.

| File | Role |
|------|------|
| `src/ui/index.html`, `app.css`, `app.js` | A three-file SPA (all three are built into the program). It covers the file browser, display control, MIDI monitor, LED panel, a MIDI mapping panel (learn/manual entry plus a writable-port dropdown), and the preset browser tab. The header's `#hack-links` span (`display:contents`, so each `<a>` stays a flex item of `.header-inner`) fills from `/api/ui/tabs` — one link per installed hack that declares `web_ui` with its Web switch on, Catalog included, so no port is hardcoded. The Display page has a third sub-tab, **Tabs** (`#dtab-tabs`), which edits that same list: up/down reorder (not drag-and-drop, since this page also runs on a phone) plus Shadow/Web checkboxes per entry, with anything past the 8-tab hardware limit greyed out. `uiTabsDirty` stops the 10s poll from overwriting an unsaved edit. |
| `src/plugins/helper/` | Python helpers, built into the binary: `formats.py` (preset formats, also used by `scripts/VST/`), `unpack.py` (archives; `Calm` writes in parts of 4 MiB and never syncs, because Live records to the same disk) and `plugin_job.py` (the command: `unpack`, `scan`, `convert`, `digests`, `originals`, `try`). `originals` makes the maker's format again out of `.vstpreset` files. `daemon/src/plugins/originals.rs` puts the files where a plugin's own browser looks: first a copy in the job's folder, then the record `originals.json`, then a rename that never replaces a file. So a cut leaves no file that nobody knows. After each removal and restart it compares the record with `state.json` and takes away what belongs to nothing. That is also how older sets get their files: a set of `state.json` that the record does not have. |
| `src/plugins/recipes.json` | The plugins we can install. See [plugin-recipes.md](plugin-recipes.md) |
| `src/pluginracks/plugin_info.py` | Python helper, run as user `ableton`: reads the parameters of a plugin |

### The Rust program

`hacks/push-manager/daemon/`. What a user sees of the two processes is in the README of Push Manager, "Two
processes".

| Process | Name (`comm`) | Work |
|---|---|---|
| Watcher | `push-manager` | `watch.rs`: opens port 7701, starts the worker, sleeps. One thread. No timer while Live has the buttons |
| Worker | `pm-parts` | Everything. Its command line never has `push-manager` in it: scripts find programs by that text |
| Guard | `pm-live` | Only while Live is stopped: `live/guard.rs`. In a session of its own, with a pipe from the worker |
| Update helper | `pm-update` | Only after the files were swapped: `update/finish.rs`. In a session of its own, `-finish-update` in its command line |
| Setup | `setup` | Only when the installer app starts it, from `/data/push-hack-setup`: `setup/`. It is not Push Manager and does not need one. In a session of its own, with its lock as stdin |

The worker gets its settings over standard input and the open port as standard output. So the port stays open while
a new worker starts: requests wait and do not fail. When the watcher dies, the kernel sends SIGTERM to the worker.
When the worker ends by itself, the watcher first writes "off" into `midiflt` and `framebuf` (`free_screen`), so
Live has its buttons and its screen at once. It also takes the mark of a region of pads out of `midipass`: the file
stays on the disk, and a Push Manager from before regions would leave the region there. The next worker gets `again` and `freed`, and paints the lights of
Live again.

When Push Manager is stopped, also for an update, the worker gives Live its buttons (`lights_at_end`). Then it tells
Live that Shift, Preference, Set, Help and Session are up, because the hook can have held back their release. Last, it
sends Live's lights. Each start does the same (`lights_at_start`), because versions up to 1.2.0 did not do it at their
end. Both use only what the hook noted in `lights`, and press nothing in Live.

A panic in a thread of the screen ends the whole worker, for the same reason.

While Live has no buttons (`midiflt` says "on"), the watcher asks the worker each 10 s if it is still there. Two
questions without an answer in 5 s each: the worker is killed, and a new one starts, as after a crash. The worker
says when it takes the buttons, over the socket that is its standard input, so nobody looks at the file in vain.
The answer comes from the thread of the web server, where no job runs. While Live is stopped (`live-stopped` is
there) the worker is never killed.

Exit code 3 of the worker: the one before it still has `files-tmp`. This is no crash, and the watcher waits longer.

The screens on the Push ask our own routes without a connection (`screen/ask.rs`). `/inside/*` is only for them:
the front answers 404.

The worker keeps `framebuf` and `mirror` open for the live picture, only for reading.

| File in `daemon/src/` | Role |
|---|---|
| `screen/mod.rs` | `Push`: start, end, the shared files, the threads. Locks: the surface first, then the list |
| `screen/surface.rs`, `home.rs`, `tabs.rs`, `hacks.rs`, `devview.rs` | Who has the screen: Live, Home, the list or an app. Home, its entries and favorites, an app's view in place of Push's device view |
| `screen/list/` | The list (Shadow UI) and a file for each tab. It draws 30 times a second, only while it is on the screen |
| `screen/window.rs`, `screen/window/` | A plugin's own window for the app that shows it (`surface.plugin_view`): `window.rs` gives that app the screen at the second press of Device View on a plugin, `host.rs` has the routes `/api/window/*` and asks the plugins' part for the app, `hook.rs` asks if the loaded hook can share the pads. Nothing here draws, and nothing reads pads, knobs or a mouse: the app does |
| `screen/midi.rs`, `decode.rs`, `lights.rs`, `remap.rs`, `power.rs` | MIDI in and out, the monitor, the lights and their restore, the mapping, the power button |
| `screen/osd.rs`, `meter.rs` | Messages and the PIN. How full Live is, for Home |
| `screen/splash.rs`, `stars.rs` | The start picture at power on: when it comes and goes, what it looks like |
| `screen/{surface,midi,display}_http.rs`, `stream.rs` | The routes `/api/surface*`, `/api/ui/tabs`, `/api/midi/*`, `/api/display/*` |
| `watch.rs`, `flags.rs`, `brand.rs` | The watcher; options and `hack.json`; name, version, addresses and keys of this build |
| `front.rs`, `front/pages.rs`, `front/file.rs`, `front/pin.rs` | Port 7701: limits, order of the routes, a log line for each request; the web page, noVNC and `/api/status`; an opened file with ranges and dates; no picture of the screen while a PIN is on it |
| `turns.rs` | One thing at a time: job, change, restart, update, Prepare. A turn is a value: it is given back when it is dropped, also in a panic |
| `screen/ask.rs` | Asks our own routes for what the screens show |
| `query.rs` | Reads the query of an address as Go does, for all routes |
| `main.rs`, `web.rs` | Start and end, the server, `work` for blocking code, `route` for a route, errors with status and text. Both put what they get in a box: else axum and tokio are compiled into the program again for each route (800 KB in all) |
| `link.rs` | What the modules share: settings, the turn, the PIN, downloads. |
| `run.rs` | Starts other programs. `Run`: a helper as user `ableton`, with limits for time and output, stopped at once when asked. `Script`: `/etc/init.d/push3`, with what a boot gives it (nice 0, no ignored signal, limits of init), because Live keeps it |
| `owner.rs` | What the plugin routes share: one change at a time here, then the turn |
| `helpers.rs` | The Python helpers and the rack template (built in), and what `plugin_info.py` says |
| `live/mod.rs` | `/api/vst3`, and the one way to restart Live: `Live::restart` (work to do while Live is off, and after it), `Live::recover` for our start. |
| `live/stack.rs` | One restart: marker, stop, wait until the old Live is gone, changes, start until a new Live stays. The rules are at the top of `live/guard.rs` |
| `live/guard.rs` | The guard: this program again with `live-guard`, in a session of its own. It starts Live when Push Manager dies or hangs while Live is stopped |
| `live/look.rs` | Which processes are Live, by command line and start time. Kills only what was noted before the stop |
| `live/prefs.rs` | The switch for plugins in Live's `Preferences.cfg`: one byte, with a backup, safe over a power cut |
| `plugins/mod.rs` | `/api/plugins`: the routes, the one job on a thread of its own, the restart, and the start: open the store, fill empty places, `Live::recover` (first of all if Live is off), end helpers that were left over, empty `tmp/`. `GET` writes nothing and waits for no job |
| `plugins/job.rs`, `plugins/{install,add}.rs` | A job. Each thing it does leaves an `Undo`; an error, a stop or a panic runs them from last to first. A job is done or stopped, never both |
| `plugins/fetch.rs`, `plugins/upload.rs` | What comes from the net: a download (`https.rs`, then size and SHA-256) and the user's files. An upload holds no thread while it waits |
| `plugins/helper.rs` | `plugin_job.py`: how it is asked, and what of its answer is believed |
| `plugins/window.rs`, `plugins/window/` | A plugin's own window: PIN, session and tokens; `screen.rs` fetches Xvnc and the compositor, `run.rs` starts and watches both programs, `pace.rs` limits their processor time, `awake.rs` keeps the Wi-Fi awake, `socket.rs` is the WebSocket, `pages.rs` catches a web page that the plugin opens, `ports.rs` gives the plugin the answer of a sign-in, `web.rs` is the door to a window that is a web page, `hand.rs` loads and saves presets for the tab PRESETS without a window, `push.rs` runs the window program for the screen of the Push (no page, no PIN, no screen of ours). `front.rs` gives it the connection, `screen/osd.rs` draws the PIN |
| `../window/` | Crate `plugin-window`, the program that loads the plugin: glibc, because plugins need it. `scripts/rust-program.sh` builds it first and `daemon/build.rs` puts it into the program. `src/plugin.rs` is its only file with `unsafe` |
| `plugins/store.rs`, `plugins/{state,disk,apply,bundles,packs,rows}.rs` | What we installed, `state.json`. Every change on the disk is one step of `disk.rs`. New files are synced one by one, never the whole disk. After a power cut before any step, the next start (`fill_empty`, `clean_up`) makes the old or the new state of it. Exceptions: of two bundles one can be in while the other still waits (the next restart of Live ends it), or a new plugin has only one of them; an update that still waited can be lost, then the plugin is what is in the plugin folder; of a job that was taking its work back a whole part can stay; and a bundle that is out already can be listed until the next restart. No file of the user changes in any of them. No step begins after Go has ended. `plugins/disk/cut.rs` cuts there in tests. `owner.lock` in the plugins folder: only one program changes it |
| `folders.rs` | `/api/live/plugin-folders`: the user's folders for plugins. |
| `update/mod.rs` | `/api/update/*`. `Updates::new` first ends an update that was cut off. `bar`, `install`, `result` are for a screen |
| `update/check.rs`, `update/sign.rs`, `update/layout.rs`, `update/settings.rs` | The daily look, the signature and the keys, the number of the service scripts, the two switches |
| `update/apply.rs`, `update/swap.rs` | Download, checks and trial run, then the renames. `ORDER` is the order; `pending.json` is written before each step |
| `update/finish.rs` | The helper after the swap, and the way back. An older version looks for `-finish-update` in its command line |
| `setup/` | `push-manager -setup look\|install\|repair\|uninstall\|state\|report\|clean`, for the installer app. `place.rs`: what goes where. `kept.rs`: copies of all that was there, and the way back. `install.rs`, `remove.rs`, `report.rs`. `push.rs`: services and Live. The service scripts are built in: the same files that `install.sh` uses. |
| `safestart/` | `/api/safestart*`: the state, **Prepare for update** and the way back. `hook.rs`: does Push3 have the hook. `offer.rs`: is an AbletonOS update offered, does one run. The quiet start: `web.rs` |
| `presets.rs` | `/api/presets*`: the scan, filters, favourites and tags |
| `script/` | `/api/live/*` but the plugin folders: the client of the Remote Script (`Script::call`), its files, the plugin tree |
| `live_log.rs` | Our line in Live's `Log.txt` |
| `origin.rs`, `names.rs` | Refuses other web sites, around all routes. `names.rs`: which names a browser may use for the Push. Push Catalog builds it too |
| `whole.rs`, `clock.rs`, `short.rs`, `https.rs`, `semver.rs` | A file that is whole or old, dates, a short program with a time limit, https, versions |
| `racks/mod.rs` | `/api/pluginracks`: the switch, and one thread for the timer and all runs. Racks off: it sleeps without a wake-up. If a cut left racks there after the switch went off, they go once at the next start. On: every 3 s it compares the times of Live's database, its `-wal` file and the folders. Not during a quiet start, not in the first 30 s after power on. If Live's list cannot be read, it tries again after 10 s, then after twice as long, up to 640 s |
| `racks/sync.rs`, `racks/list.rs` | One run. New racks are written hidden, then the list `.pluginracks` with old and new names, then each rack gets its name, then old ones go: after a cut anywhere each rack of ours is on the list. A rack that the user saved leaves the list and is never touched |
| `racks/configs.rs` | `Default.appc` for each plugin, and `configs.json` with the hash of each file we wrote |
| `racks/params.rs`, `crates/push-rack` | Which parameters go on the encoders; the XML of a rack. The same results as the old Go code: `testdata/recorded.json` came from it and cannot be made again |
| `racks/top.rs` | A folder that racks and folders are written in: no link is followed, a file is hidden until it is whole, and one that changed meanwhile stays: a file is swapped or moved out first and looked at again |
| `tmp.rs` | The folder `files-tmp`: one worker at a time (waits 2 s for the one before, else exit code 3 without a line in the log), emptied at the start. A wrong owner or mode is put right. Refused if it is no folder or a link |
| `rest.rs` | An answer before the whole body has come (403, 413, 507): the client can read it before the connection closes |
| `files/place.rs` | The only way to a file of the user: checks the path and its links, then opens folder by folder without any link |
| `files/list.rs`, `files/change.rs` | `list`; `delete`, `copy`, `rename` |
| `files/transfer.rs`, `files/form.rs` | `download` and `upload`; reads the multipart form as it comes |
| `files/drives.rs` | Limits for work on drives, so that one that hangs cannot take all 24 threads: 3 for each drive, 12 for all. All file routes start their work through it. A request waits for its drive before it takes a thread, and holds no other drive while it waits. A file or folder that is dropped on the thread of the server is closed on another thread (`Opened`), because closing can hang too |
| `files/shelf.rs`, `files/steps.rs` | Where new files lie until they are whole, and what is saved before the answer. Writing in steps, 1 GiB free, one writer for each disk. `steps/way.rs`: the disk of `/data`, where Live records. New files and folders are synced one by one there, in groups of 64. `steps/range.rs`: `sync_file_range`, the only `unsafe` of this program |
| `files/zip.rs`, `files/zip/sound.rs` | Writes a ZIP while it reads. Looks at each block of 256 KB first: leaves it as it is, packs it with our own small packer for sound, or with `miniz_oxide` |
| `system.rs`, `system/` | `roots`, `stats`, `unmount`, USB input with a time limit for `modprobe`. `watch.rs`: the warnings for battery, memory, disk and heat, and the time until the battery is empty |
| `picture.rs` | `screenshot` and `mirror`. No work without a viewer |
| `report.rs`, `qr.rs` | The support report: a ZIP in memory for one hour, made from the report of `setup/` and the ends of our logs. `qr.rs`: a QR code as squares and as SVG, for the report and for the System tab of the Push |
| `tests.rs`, `tests/go.rs`, `tests/part.rs` | What all tests share. `Part` in `part.rs`: an `App` and an `Owner` for a test of one module, with our own end to play with |

`make` (Docker) builds `push-manager`. The file is committed, together with the hashes of its sources and of itself
in `push-manager.sources`. Run `make` and commit both after a change of `daemon/`, `window/` or `src/ui/`, of the
crates that it uses, of the Python helpers, of the rack template
(`scripts/VST/templates/vst3-instrument.adg.xml`), of `VERSION`, `brand.env`, `keys/` or `hack.json`, of
`scripts/rust-program.sh`, or of the root `Cargo.toml` and `Cargo.lock`. The same sources give the same bytes.

`make test-rust` (Docker) builds its tests once and runs them three times, on the processor of this computer:
all of them, then the one with a real mount (`SYS_ADMIN`), then those with
FAT and ext4 images that are pulled out in the middle (`--privileged`, because of the loop devices).
`make test-rust-push` runs them as x86-64 programs, as on the Push (Rosetta on a Mac), before a release. How the whole
program is measured is in `hacks/push-manager/test/README.md`.

### The live link

`plugin-link` (`crates/plugin-link/`) is a small VST3 of ours that Live loads in front of a plugin. Through
it the page can show the plugin's window.

**The plugin's own window** (when the plugin is in the Set and its link is on; not for a Windows plugin whose
window is a web page). No second
copy of the plugin is loaded. A plugin draws on the screen that Live's process has (`DISPLAY`, `:0` on the
Push). Nobody sees that screen: it has no monitor, and Live's own window there is empty.

- The window program asks the link (`W`). The link's thread asks the real plugin for its window
  (`createView`), makes a window on Live's screen, in the corner, on top and without the window manager, and
  puts the plugin's window in it (`src/view.rs`). It is the frame and the run loop of that window: the
  plugin's timers and its X events run on the link's thread, only while the page shows the window.
- Before the link loads the real plugin, it calls `XInitThreads` (`x_for_threads` in `src/real.rs`). Live does
  not, and libX11 before 1.8 does not do it alone. A plugin that draws with OpenGL in a thread of its own
  (Vital) uses one X connection from two threads then, and libX11 ended Live, not each time (seen on a Push on
  2026-12-30). X connections that Live has open already stay as they were.
- Live's screen is 1024 x 768 at first. Before the link loads the real plugin, it makes the screen 2560 x 1600
  (`roomy` in `src/view.rs`), and it stays so. A Windows plugin needs that: Wine keeps the size that the
  screen had when its first program started, and draws nothing outside of it. If a plugin's window is larger
  still, the link makes the screen larger, and puts the old size back when the window closes.
- **Windows plugins.** Our build of yabridge gives Live no editor (`bridge/README.md`, patch 4), unless a
  `yabridge.toml` above the plugin says `editor_enabled = true`. Push Manager writes that file into
  `/data/.vst3-linked/` (`links.rs`), where a plugin is only while our link is in front of it. So only the link
  can ask such a plugin for its window, and Live never gets one: the link gives Live none. The file is
  removed when no plugin is behind a link any more, and by `lib/links-out.sh`. One that the user changed
  stays. yabridge reads it when the plugin's process starts, so a new file works after the next
  **Restart Live**. Until then the page shows a second copy, as before.
- A Windows plugin whose window is a web page gets the second copy: the window program looks for the text
  `WebView2` in the files of `Contents/x86_64-win` (`is_web` in `window.rs`). In Live nothing stands where
  such a plugin looks for the browser, so its window would stay white there.
- The window program does not load the plugin (`hacks/push-manager/window/src/mirror.rs`). It reads the
  picture from Live's screen (X Damage tells what changed, 25 pictures a second at most) and draws it into
  its own window on the page's screen. X writes each picture into shared memory, which the window program
  reads as a file (MIT-SHM by file descriptor; through the connection if X has none). A plugin that draws
  with the graphics card gives a whole new picture each time, so the window program compares it with the
  last one and draws only the part that differs; once a second it draws all of it. Mouse and keys from the page go to Live's screen with XTEST. The
  mouse stays inside the plugin's window. A key is sent only when the plugin's window has the focus there:
  the window program gives it the focus first, so no key ever reaches Live's own window. The shape of the
  mouse cursor there (XFixes tells of each change) becomes the cursor of the window on the page's screen. The
  window that the plugin's window is in gets an arrow, for a plugin that sets no shape.
- A preset from the Plugins page goes to the plugin in Live as a state (`S`), and its window shows it.
- **The pace** (`hacks/push-manager/window/src/pace.rs`). Live's screen has no monitor, so X shows a new
  picture of a plugin only once in a second there: a click would be seen seconds later. An output with a
  monitor has a clock, and X shows pictures at its rate. So while mouse, keys or a preset come, the window
  program switches on one output that nothing is plugged into (HDMI first), with a mode of its own
  (`push-hack-pace`, 30 pictures a second), and switches it off 2 seconds after the last one. The mode is
  as large as the plugin's window, 1024 x 768 at least. When the window grows out of it, the mode goes at
  once, and the new one is made when the size has been still for 0.4 seconds: a window that grows step by
  step switches the graphics chip once, not at each step (until then, one picture a second). It must
  never be smaller than the window: X keeps the mouse inside the outputs that are on, so with a smaller
  mode the mouse did not reach the rest of a large window. How large a window is depends on the plugin
  and on the screen of the user's computer (a screen with two pixels for one doubles it). If no output
  takes that size, a mode as large as the screen is tried. A very large mode gets fewer pictures a
  second, so that the clock stays below 160 MHz. It never changes the size of the screen. If a monitor is connected, or no output takes a mode, there is
  no pace and the window works at one picture a second. A change that does not come from the page (a knob
  on the Push) shows in the window 1 to 3 seconds later. Measured with one synth on a Push: no cost while
  nothing is done, about a fifth of one processor core while the mouse moves.
- **The cost:** the code of the plugin's window runs inside Live, on our thread. If it crashes, Live ends.
  The second copy below does not have this risk.
- **For the screen of the Push** (`hacks/push-manager/window/src/mirror/push.rs`) the window program has no
  window and no screen of its own, and never a second copy. It writes a part of the picture into one
  file in memory (`crates/push-draw/src/strip.rs`: a head with a count, then the pixels; the count is odd while
  the pixels are written, so a reader never shows half a picture). The part is what the screen shows,
  960 x 160 pixels, with 64 pixels more on the left and right and 48 more above and below: 1088 x 256.
  The app that shows the window (`surface.plugin_view` in its `hack.json`, for example the add-on
  Plugin Window) tells it in lines what the mouse does (`at`, `down`, `up`, `wheel`, `strip`), up to 60
  times a second while the mouse moves: through `/api/window/tell` of Push Manager
  (`daemon/src/screen/window/host.rs`), which passes them on. The app reads the file and draws it, with
  a thread that only draws: the pointer 60 times a second, and the picture that is there moved to where
  its part is now. So the pointer never waits for the plugin, and a part that moves shows real pixels
  at its edge before the next picture comes (25 a second, 50 while the part moves). The file belongs
  to Push Manager's process: `tell` says its path under `/proc`, with device and inode, and the app
  opens it only to read. When nobody looks (`rest`), the program lets go of the
  mouse buttons, puts the mouse into the window's corner, takes the pace away, and looks if another
  window lies over the plugin's: a menu or a question. It sends Escape to close it, four times at most,
  and says `over` if that did not help, `free` when it has gone. It closes the plugin's window (`close`)
  only when two looks in a row found nothing over it. Push Manager never puts such a window away while
  its program runs: another window, on the Push or in a page, comes after its end, and a page gets none
  while the Push shows one (`push_away` in `plugins/window/push.rs`).
  While somebody looks, it reads which windows lie over the plugin's on Live's screen (`Reach`): every
  150 ms, at once when X tells of a window that came, went or moved, and again right before a click. The box around them is the size that it reports (`open W H`), the picture shows them and
  black beside them, and clicks go only into them: beside them is Live's own window. A window that
  comes up where the strip does not show it is said once (`look X Y`), at a later look, and the app
  puts the pointer and the part there.
- **How far the mouse goes there.** The pace (below, "pictures at the rate of a monitor") switches an
  output on, and X keeps the mouse inside of it. For the page the output is as large as the plugin's
  window. For the Push it is as large as all that the mouse reaches (`pace_for`): a question in the middle
  of Live's screen is outside of the window. An output that is too small goes at once, and the larger one
  comes when the size has been still for 400 ms. Before each click the program asks X where the mouse is
  (`points`), and does not click if X held it back.
- **Where a plugin's other windows are.** Live's screen has a window manager, xfwm4. It keeps every
  window that it manages below four windows of its own at the edges of the screen, and the link's window
  takes no window manager and is raised: so a managed window can never lie over the plugin's window. A
  menu of Windows itself is not managed and lies above. A question and a menu of a JUCE plugin are
  managed and lie below. The window program counts both as the plugin's (`is_plugins`): all above ours,
  and below ours what came after we came or says the plugin's own process (`_NET_WM_PID`, which Wine
  sets). What showed when we came is Live's own. Live's process is the other end of the link's socket
  (`SO_PEERCRED`): a window that says that process is never the plugin's. A window of the plugin that a
  window of Live lies over (`covered`) counts for the wait, but is not shown and gets no click. Where a counted window is behind ours, ours gets a hole
  (`uncover`, X Shape on the link's window), so X shows the lower window there and gives it the mouse.
  xfwm4 does not let another program change the stack of its windows, so this is the only way from
  outside of Live. Only the window for the Push does it, not the one in a web page.

**A second copy** is still what the page shows for a Windows plugin whose window is a web page, and for a
plugin that is not in the Set.
The link joins the copy to the plugin in Live:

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

Our program is built into `push-manager` (`daemon/src/plugins/plugin-link.so`, committed), so every
install, release and update has it. After a change of `crates/plugin-link`, run
`make -C hacks/push-manager plugin-link all`, and commit `plugin-link.sources` too: with it,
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

### Windows that are a web page

Some Windows plugins (JUCE's `WebBrowserComponent`, for example) draw their window with Microsoft's WebView2. The
part of Microsoft that is in the plugin only loads the real library from a folder. For the window's program,
and never for Live, `WEBVIEW2_BROWSER_EXECUTABLE_FOLDER` names a folder of ours, with
`EBWebView/x64/EmbeddedBrowserWebView.dll` from `crates/web-view`. The user's browser is then the web view:

- **The library** (`com.rs` makes the COM objects from the lists in `slots.rs`, `view.rs` has the methods) serves the
  page on a random port of `127.0.0.1`, with a key: what the plugin answers to `WebResourceRequested`, its folders
  (`SetVirtualHostNameToFolderMapping`), its files and its texts. A script before the page's own ones
  (`page.js`) gives it `window.chrome.webview`, sends its messages and turns its addresses into ours. The
  plugin's messages and scripts come as events. All calls to the plugin are on the thread of its window (`Door` in `win.rs`).
- **Where the page is**, it writes into the file in `PUSH_HACK_VIEW`: place, sharpness, if a menu covers it, port and key.
- **Push Manager** (`plugins/window/web.rs`) reads that file and believes nothing in it. Port 7705 is open only while such a window
  is. A token from `POST /api/plugins/window/web`, good once, becomes a cookie for one browser. The key and the port of the
  library never leave the Push.
- **The user's hand.** Only what the user does in a window changes the plugin in Live, and the window's program sees presses
  only on its own screen. So `page.js` says `POST /__push/hand?1` when a button or a key goes down in the page, and `?0` when none is
  down, in front of the messages that come from it. Push Manager answers this itself and tells the program (`hand 1`, `hand 0`).
- **The page** is a frame over the picture. It has another port, so another origin: the plugin's page can read nothing of
  ours, and `origin.rs` refuses what it sends to port 7701.

What we do not have answers `E_NOTIMPL`. A plugin that wants the picture of the page (`CompositionController`) cannot work:
the page of the window says so. An address on the internet opens like any other page of a plugin (`pages.rs`).

The library is committed (`daemon/src/plugins/window/web-view.dll`). After a change of `crates/web-view`, run
`make -C hacks/push-manager web-view all` and commit `web-view.sources` too. `slots.py` makes `slots.rs` from
Microsoft's `WebView2.h`, only for a newer one.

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
- **On again:** they come back as every staged plugin does. While Wine is damaged, or of another build (`old`), none goes in.
- **Edit live:** before a Windows plugin goes to `staged/`, our bundle of the link goes out from in front of
  it (`links_out`). The switch of the link stays, so the link is back in when the plugin is.
- **Sleep:** a Windows plugin that is silent for some time sleeps in the bridge (`bridge/README.md`, patch 25).
  The switch of each bundle is a file in `windows-plugins/awake/` (`Store::set_sleep`), because the bridge
  reads it inside Live. It is not in `yabridge.toml`: that file can be the user's. It works when Live makes
  the plugin active the next time, without a restart. A plugin for Linux does not go through the bridge, so
  it never sleeps.
- **Open window:** Wine is not deleted while the window of a Windows plugin is open. Delete then says so.
  It also deletes the window's own Wine folder, `plugin-window/run/wine/`, and `settings.json`.
- **Settings:** what a plugin stores in the registry of its window waits in `windows-plugins/settings.json`.
  A restart puts it into Live's registry (`Store::give_settings`) after the plugins, before Live starts.
- **Delete:** after a restart, with Live back, `tidy` deletes the staged Windows plugins and their recipe
  presets, then Wine. Never while one of our Windows bundles is in `/data/.vst3/`, or while a program still
  uses Wine (it waits 30 s for that). If it fails, the next
  restart tries again.

### How plugins are installed

`daemon/src/plugins/`, `live/` and `racks/` do this work. The table of `daemon/src/` above has the files.
For a recipe it downloads, unpacks, checks the plugin, puts it in place, then converts, tries and adds each
preset set. For the user's own files (`plugins/add.rs`) it does the same without a download.

- **Helpers.** They read untrusted files and load plugins, so they run as user
  `ableton`, at nice 19, in their own process group, with a time limit: 30 minutes for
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
- **The restart.** `Live::restart` (`live/mod.rs`) is the only code that stops and starts Live for plugins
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
- **Live quits first.** `kill -9` made each new Live ask to recover the Set. So before the script,
  only Live gets a SIGTERM, and saves its preferences and ends by itself. Its launcher would
  start a new one a second later, so the script runs at once. If Live asks to save the Set, we
  see that in the list of its windows (`live/windows.rs`, plain X11) and wait. Rule 17 in
  `live/guard.rs`.
- **Live starts as at a boot.** push-manager runs at nice 19 and with one signal ignored, and
  a program inherits both from the one that starts it. So the script gets nice 0, default
  signals, the limits of init, umask 022, the folder `/`, a session of its own and the
  environment of the boot (`run.rs`).
- **Not during an update.** An update of this software restarts push-manager. So it does not start
  while a plugin job or a restart of Live runs, and no job starts during an update.
- **The marker.** `live/stack.rs` writes the file `live-stopped` before it stops Live, and
  removes it when Live runs. The first line is the boot id
  (`/proc/sys/kernel/random/boot_id`), then comes one line for each old process. After
  another boot the same numbers can belong to other programs. So a marker with another boot
  id, or with none, says only "Live was stopped", and nothing is ended because of it. Before
  each `kill -9`, the number, the start time and the command line must be the ones that were
  written down. If the marker cannot be written, or there is no boot id, Live is not stopped.
- **The guard.** Nothing starts a dead push-manager again by itself. So before the stop,
  push-manager starts itself a second time as a guard (`pm-live`, from its own running program and
  not from the file, so an update of the file does not matter). No guard: Live is not stopped. The guard holds a
  lock (`flock`) on the marker and listens on a pipe. push-manager tells it the number of
  each `push3` script before the script may run, and `done` at the end. If the pipe closes
  (push-manager died), or nothing comes for 180 seconds (it hangs), the guard waits until
  the last script is gone, 30 seconds at most, and then does the same steps as above.
  From then on it gives no more permission, so there are never two starts at the same time.
  When the system goes down, it starts nothing. If the guard dies, push-manager goes on
  alone. All rules: top of `daemon/src/live/guard.rs`.
- **The next start of push-manager.** `Live::recover` finds the marker, waits until the guard
  is gone and the old Live too, waits 5 seconds, and starts Live if it does not run. This
  comes before all other work on plugins. If the old launcher and any Live still run after 30
  seconds, Live was never stopped, and nothing is ended. If only its launcher is gone, a stop
  had begun, and `recover` finishes it. Before it decides, it ends a `push3 stop` that still
  hangs: that would end Live later. A plugin whose place was empty then shows after one more
  restart of Live. If the marker is from before the boot, and the boot was less than 90
  seconds ago, the order is the other way round, because the system starts Live itself: first
  the plugins, then `recover` waits for Live.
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
unmount, push-manager deletes `/tmp/.automount-<name>` so the drive
can re-mount after a replug.

### Wine and yabridge

Windows plugins need Wine and yabridge. The Rust module `daemon/src/winplugins/` puts them on the
Push and runs the installers of plugins. The switch and the plugins themselves belong to
`daemon/src/plugins/`, which knows only the trait `Windows`.

```
/data/push-hack/windows-plugins/
  runtime/    Wine 11.0, libunwind, our yabridge, a Vulkan driver and DXVK. Can be replaced. Belongs to root
  prefix/     Wine's Windows drive: settings and licenses of the plugins. Belongs to ableton
  parts/      optional: packages that you put there by hand
  awake/      an empty file X.vst3 for each plugin that must not sleep. The bridge looks for it
  vulkan-works  there while the Vulkan driver works on this Push. Holds the name of the chip
/data/.local/share/yabridge -> runtime/yabridge
```

**Turn on** (`host.rs`), also to repair:

1. It stops if another yabridge is at the place of the link, if less than 3 GB are free, or if this
   build has no address for our yabridge.
2. It downloads four packages of Wine and Ubuntu, our yabridge ([bridge/README.md](../bridge/README.md)),
   four packages of Ubuntu for Vulkan, and DXVK 2.4.1 from its makers, 270 MB together. Size and SHA-256 of each are in the code. A file in `parts/` with the right name, size
   and SHA-256 is not downloaded. The name is the end of the address, for our yabridge the end of
   `BRIDGE_URL` in `brand.env`.
3. It unpacks them into `runtime.new`. Programs get the loader path of the Push,
   because the Push has no `/lib64`.
4. It makes the Windows drive in `prefix.new`, or brings the one that is there up to date. The first
   start of Wine has no screen. All later programs need one, and a Wine server that was started
   without a screen gives none. So it waits until Wine has ended (`wineserver -w`) before it uses
   the screen.
5. It writes all of it to the disk, in groups of 64 files with one sync each. Then the new folders get
   their names. An error or a power cut before that leaves the old state.

**Direct3D with the graphics chip.** Many Windows plugins draw their window with Direct3D or
Direct2D. Wine's own Direct3D draws with OpenGL, and some windows stay empty with it. DXVK draws
Direct3D 9 to 11 with Vulkan. AbletonOS has no Vulkan, so the runtime brings it:

- `runtime/lib/`: Vulkan's loader, Mesa's driver for Intel chips (`libvulkan_intel.so`, 23.2.1) and
  `libwayland-client`, which the driver needs and AbletonOS 3.23 does not have. The other libraries
  that the driver needs are the Push's own.
- `runtime/vulkan/`: `intel_icd.json`, which names the driver for the loader, and `vulkaninfo`, the
  test program of Vulkan's makers. `VK_ICD_FILENAMES` points at the list, so the loader looks
  nowhere else.
- `runtime/dxvk/`: DXVK's libraries for 64 bits. `d3d9.dll`, `d3d10core.dll`, `d3d11.dll` and
  `dxgi.dll` are also copied into `system32` of the Windows drive, in place of Wine's copies.

The copies alone change nothing. `WINEDLLOVERRIDES` decides which Direct3D a program gets. Wine's
set-up and the installers always get Wine's own. A plugin gets DXVK only while the file
`vulkan-works` is there: its start script (`yabridge-host.exe`) looks at each start of a plugin.
A window that opens without the graphics chip sets `PUSH_HACK_PLAIN_DIRECT3D`, and the script then
keeps Wine's own: a screen without the chip cannot show what Vulkan draws.
Push Manager makes or removes the file after it asked the driver with `vulkaninfo --summary`
(`winplugins/vulkan.rs`): after Wine was prepared, and at each start of Push Manager. Yes means a
device that is no processor, with Vulkan 1.3 or newer. So after an AbletonOS update that takes a
library away, plugins get Wine's own Direct3D again, and the log says which library is missing.
On a Push 3 with AbletonOS 3.23 the answer is yes: Vulkan 1.3.255 on Intel UHD Graphics (TGL GT2),
and the driver can show pictures on Push's own screen. Serum 2 draws its window with DXVK there.

**One picture behind.** A plugin's window in a host is a child window, and Wine draws such a window
off-screen: the plugin's picture goes into a hidden X window, and Wine copies it to the visible
one right after the plugin shows it. With Vulkan's usual "wait for the screen", the driver puts
the picture into the hidden window a moment later. So Wine copied the picture before, and the
window was always one picture behind. A plugin that draws all the time hides this. A plugin that
draws only after a change (Serum 2) stayed black until the first click, and showed each change one
step late. Wine 12.0-rc3 has the same code. Two lines in Wine's environment (`environment` in
`winplugins/run.rs`) end it:

- `MESA_VK_WSI_PRESENT_MODE=immediate`: the driver puts each picture in at once. Measured on a
  Push 3 with Serum 2: the picture is there at each open, and the hidden and the visible window
  are the same after each change.
- `DXVK_FRAME_RATE=60`: nothing waits for the screen any more, so DXVK holds a plugin that draws
  without a pause to 60 pictures a second.

A plugin that draws with OpenGL, or with Wine's own Direct3D, does not read these two lines.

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
- Nothing waits for it. The turn is free again (`Owner::lend`), so **Prepare for update** and an update of Push
  Hack work. A restart of Live ends the installer first (`Owner::clear_the_way`). Then the job asks for its
  turn again.
- The installer and its window end together: when it has ended, with **Done**, with **Cancel**, after 15 minutes
  without use, above 800 MB, or with less than 1.5 GB free on `/data` (this one holds for a silent run too). Only the programs of the job are ended. The pace (`pace.rs`) holds only
  the screen's programs, not the installer: it has nice 19, and Wine's server could wait for it.

After any run: new `.vst3` files and folders move out of the Windows drive. New files in `ProgramData` and
`users` are copied, only presets (2 GB and 20,000 files at most). It follows no links.
If there is no VST3 plugin, the page names the new VST2, AAX and CLAP plugins.
After an error or **Cancel**, only the new `.vst3` files go: what else the installer wrote stays on the drive, and
the page says so. Services and autostart entries of an installer are not looked for: Wine can start them
with its next server.

**Priority** (`priority.rs`): Live's limit for realtime priority is 0. `watch` raises it to 60, and the
limit for locked memory to 256 MB, soon after each start of Live. The plugins' processes get
the same limits.

## Push Display (`hacks/push-display/`)

An LD_PRELOAD hook — a shared library in Rust (`hook/`), injected into the Push3 process only
(it checks that `/proc/self/comm` equals `Push3`). It intercepts
`libusb_bulk_transfer` for display overlay and takeover, and
`snd_seq_event_input` for MIDI neutralization. For its first 8 seconds it leaves the screen alone,
but for mode 3, the start picture of Push Manager, which works only in its first 12. It shows no picture of its own: the
screen is the Push app's until a hack or Push Manager asks for it.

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
| push-manager `daemon/src/safestart/` | Reads the state. **Prepare for update** and the way back. Quiet start. Warns before an AbletonOS update |
| push-catalog | Keeps `enabled-hacks`. `-suspend`, `-resume` and `-repair` |

Nothing here restarts Live by itself. Every error leads to a start without the
hook. State files and open questions: [push3-internals.md](push3-internals.md),
"Safe start".

PushHack (the shared MIDI Remote Script, `remote-script/PushHack/`) gives every
hack one way into Live: JSON lines over `127.0.0.1:7704` and `/tmp/push-hack.sock`.
It replaces `PushHackBrowser` and `PushHackArrangement`; their old protocols were removed in script 0.4.0. Protocol, namespaces and topics: [pushhack-remote-script.md](pushhack-remote-script.md).
`install.sh` and the update of this software put it in Live's User Library; the user
selects it once in a control-surface slot. The old Browser Bridge hack
([federico-pepe/push-hack-browser-bridge](https://github.com/federico-pepe/push-hack-browser-bridge))
is retired: it is no longer in [catalog/catalog.json](../catalog/catalog.json).

## Push Catalog (`hacks/push-catalog/`)

A static Rust program on port 7702. It is an on-device installer for community
hacks: browse and install from a phone, with no SSH or build toolchain needed.
It needs no Python and no shell, except to run the init scripts.

**Model:** Push Catalog hosts no binaries. `catalog/catalog.json` (in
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
| `daemon/src/main.rs`, `flags.rs` | Start, `-version`, `-repair`, `-suspend`, `-resume` |
| `daemon/src/web.rs`, `origin.rs` | The web server. See [api-reference.md](api-reference.md) for its routes. A hack id is checked against `^[a-z0-9][a-z0-9-]{0,63}$` first. A page of another web site cannot change anything (403), same rule as in Push Manager |
| `daemon/src/catalog.rs` | The list for the page: `catalog.json`, then each hack's live `release.json`, 8 at a time (or `release_url`, for local entries). A hack that does not answer gets `null`, the list still comes. Adds `installed_version`, `update_available`, `port` and `web_ui` from the installed `hack.json` |
| `daemon/src/fetch.rs`, `archive.rs` | Download and unpack, with limits. What an archive may bring |
| `daemon/src/store.rs`, `store/` | Install, update, remove, on, off, repair. An update is the same as an install |
| `daemon/src/service.rs`, `lock.rs`, `live_devices.rs` | Init scripts and start links; one action at a time; entries in Push's browser |
| `src/index.html` | A single-file, responsive web UI. Catalog cards sit in a 3-column grid that collapses to fewer columns on narrow or phone widths, through CSS grid `auto-fill`. Each card shows the hack's name, description, author, the `github_repo` it installs from (linked to `homepage`), live version, last-updated date, and `requires` tags. An installed hack that declares `web_ui` in its `hack.json` gets an "Open" link straight to that hack's own UI (`installed_port` and `web_ui` are read off the installed copy, alongside `installed_version`). Install, Update, and Remove buttons (Update shows, with an "update available" tag, when `update_available` is true) open a popup modal that shows the output live, instead of a persistent log pane. |

## On Push (deployed layout)

```
/data/push-hack/
├── hacks/push-manager/   push-manager binary + hack.json
├── hacks/push-display/   push_hook.so, framebuf shm, midiflt shm, lights shm, start-guard,
│                         guard-watch, known-os, guard/ (state of the start check)
├── enabled-hacks         catalog hacks that are on, one id per line
├── half-installed        only while Push Catalog replaces files of a hack,
│                         or after that was cut: ids of these hacks, one per line
├── plugins/              state, helpers and waiting plugins of the Plugins page (see
│                         "How plugins are installed")
├── plugin-folders.json   optional: folders for the PLUGINS tab and the web Browser
├── update/               settings.json, release-state.json, last_result.json (and pending.json,
│                         staging/ only while an update runs)
└── logs/                 push-manager.log, push-hook.log, update.log
```

## Root and `ableton`

Push Manager, Push Catalog and every hack with a program run as root. Live and its plugins run as
`ableton`. **This is not a protection: a plugin that Live loads can take over the Push.** Do not build
a feature that needs it. Two reasons, seen on AbletonOS 3.23:

- `/data` belongs to `ableton`. So it can rename `/data/push-hack` and put another folder there, also
  if every file in it belongs to root.
- AbletonOS itself gives `ableton` ways to become root, without our software: the folder with the SSH
  keys lies in one that `ableton` owns, and `ableton` is in the group that may write to the raw disk.
  We have not tried them. We cannot close them: they are in Ableton's system.

What we do instead: users install only plugins that they trust, and our programs open files carefully (no
links, no way out of a folder) against broken archives and mistakes.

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
  The table of named colours was wrong for every entry
  until 2026-08-18 — it claimed a Push-2-derived even/odd split that does not
  hold for Push 3 (each of the 128 raw velocities is its own distinct
  color). The fix rebuilt the table from that doc's SysEx-queried data; see
  that file's header comment for the full story. Trust that doc over any
  claim `colors.go` makes about its own source.
