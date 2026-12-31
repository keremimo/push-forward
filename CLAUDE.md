# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

> **Doc sync rule:** Keep this file, all `docs/` files, and `README.md` in sync with every code change. If a change affects behaviour, APIs, architecture, or known issues — update the relevant docs in the same commit. Save all implementation plans to `/plans/` with filename format `YYYY-MM-DD-title-of-the-plan.md`. They stay on the owner's computer: never commit them, and never link to them from a file in the repo. Update [CHANGELOG.md](CHANGELOG.md)'s `## [Unreleased]` section in the same commit as any change worth noting to a future reader — new behavior, a fix, a changed API. Skip internal refactors and trivial edits.

> **Writing-style rule:** When writing or editing code comments, use the `caveman` skill. When writing or editing technical documentation (`docs/`, README files, hack-level READMEs, `CHANGELOG.md`), use the `simple-english` skill.

## Push family context

Shared facts for all Push repos (repo map, git identity, cross-repo hardware facts):

@~/.claude/push-family.md

## Project

`push-hack` — extensible hack framework for Ableton Push 3 (Intel Linux, runs full Ableton Live). Deploys via SSH. Never modifies system partition. Only three hacks are core — built from this repo, installed directly via `install.sh`: Push Manager (web file browser + display control, port 7701), Push Display (LD_PRELOAD display hook), Push Hack Catalog (on-device installer for community hacks, port 7702). A fourth part, the **PushHack Remote Script** (`remote-script/PushHack/`), is also core: the one script every hack uses to reach Live. Everything else is optional: each hack lives in its own repo and installs through Push Hack Catalog. The full list of community hacks is in [catalog/catalog.json](catalog/catalog.json). Push-catalog assigns each one a port dynamically at install time — see "Ports" below.

**No Go in this repo.** What was Go is Rust now. The old shared Go module `core/` was removed on 2026-12-29 (it is in git before that). Community hacks in Go get it from the original project's repository, with a tagged version: what they rely on here is in [docs/contract.md](docs/contract.md), tested by `make test-hacks`.

Shared code goes into the Rust crates `push-draw`, `push-map`, `push-midi`, `push-rack`, `push-screen` and, for add-ons, `push-app` and `push-device` ([docs/architecture.md](docs/architecture.md), "Shared Rust crates"). Add-ons name them by git commit (`rev`), so a change reaches an add-on only when it takes a newer commit. `unsafe` there only in `push-midi/src/sys.rs`, `push-device/src/sys.rs`, `push-screen/src/map.rs` and `push-screen/src/usbfs.rs`, in `hacks/push-manager/window/src/plugin.rs` (the program that loads a plugin for its window), and in the tests that count memory (`tests/memory.rs` in `push-device`, `push-midi`, `push-draw` and `push-screen`). `plugin-link` runs inside Live, `unsafe` only in its `com.rs`, `real.rs`, `wrap.rs` and in `tests.rs`. `web-view` runs in the program of a Windows plugin's window, `unsafe` only in its `com.rs`, `win.rs` and `view.rs`. Never a reference into memory shared with Push3.

**Core constraint:** Push is a live performance tool. Hacks must not crash it, hog CPU, or consume significant memory.

**⛔ Hard safety rules — never violate, no exceptions:**
- **Never modify `/boot/`** — bricks Push.
- **Never modify `/opt/`** — read-only system partition. Contains Push3 app, firmware, assets.
- **Never modify kernel parameters** — no `sysctl -w`, no `/proc/sys/` writes affecting stability.
- **Never write to `/etc/`** except: `/etc/udev/rules.d/99-push-hack-*.rules`, `/etc/init.d/push-hack-*` and their links `/etc/rc*.d/*push-hack-*`, the start-guard line in `/etc/init.d/push3`, and `/etc/init.d/push3.push-hack.*` (temporary, so that `push3` is replaced in one step). All managed by install/uninstall scripts.

## Commands

### Build
```bash
make -C hacks/push-manager             # all three in Docker
make -C hacks/push-catalog
make -C hacks/push-display             # push_hook.so
```

**Release version:** the `VERSION` file at the repo root (for example `0.1.15-alpha`) is the one source of the repo's release number. The push-manager and push-catalog Makefiles stamp it into the binary. Change `VERSION` in the release commit, rebuild both binaries, and tag `v` + that string.

**Rust version:** `rust-toolchain.toml` at the repo root, and the same number with the image in `scripts/rust-program.sh`. The same source gives the same bytes on every computer. After a change of the version, rebuild all programs.

**Name and addresses:** `brand.env` at the repo root is the one source of the product's name, the text at power on (`SPLASH`), the update address and the catalog address. Never write one of them anywhere else. The Makefiles stamp the values in, the scripts source the file. After a change, rebuild both binaries. If `UPDATE_URL` is empty, a build never asks for updates. `install.sh` stops if `CATALOG_URL` is empty. The keys for updates are in `keys/`, not in this file. The inner `push-hack` (folders, services) does not come from there and stays: hacks rely on it.

**Committed pre-built binaries:** `hacks/push-manager/push-manager` and
`hacks/push-catalog/push-catalog` are git-tracked (unlike `hacks/*/build/`,
which stays gitignored) so `./scripts/install.sh` works with no Rust or Docker on a fresh clone — see `.gitignore`. `push-display/push_hook.so`
is committed the same way. **Whenever you change what a program is built from (its `daemon/`, `src/ui/`, a
crate it uses, the root `Cargo.toml` or `Cargo.lock`), rebuild and commit it in the same commit:**

```bash
make -C hacks/push-manager && git add hacks/push-manager/push-manager hacks/push-manager/push-manager.sources
make -C hacks/push-catalog && git add hacks/push-catalog/push-catalog
sh scripts/program-sources.sh check   # is push-manager the one of these sources?
```

A stale committed binary silently undoes the source change for anyone who
installs without `--build`.

### Test
```bash
make test    # the shared crates (tests and clippy). Needs only Rust
make test-hacks   # what community hacks rely on, against the committed programs (Docker, half a minute)
make test-manager   # the plugin install's Python helpers
make test-scripts   # package-release.sh (needs make, python3), the keys built into push-manager and sign-release.sh (Rust, git), the version of the committed programs and install.sh --repair (Docker)
MINISIGN=/path/to/minisign bash scripts/test/sign_test.sh   # sign-release.sh with the real minisign 2, not the stand-in
bash scripts/test/name_test.sh   # the name is only in brand.env (needs python3)
make -C hacks/push-display test-guard   # start guard, watcher, service, install and uninstall (Docker)
make -C hacks/push-display test-rust test-compare   # Rust hook, its Plugins script, and C against Rust (Docker, python3.11 and python3.14)
cargo test -p push-draw   # drawing in Rust: must give the pixels recorded from Go. In Docker, as built for the Push: scripts/rust-program.sh --test push-draw
cargo test -p push-map   # numbers and names of the controls of Push 2 and Push 3. Builds on every system
cargo test -p push-midi   # MIDI in Rust: must send and read the bytes recorded from Go. On a Push, `examples/seqcheck.rs` asks the real kernel
cargo test -p push-app   # for add-ons in Rust: the loop, the session with Home, the line to Live, against made-up ones. Needs no Push
cargo test -p push-device   # an add-on's devices in Live, with a made-up plugin. With the real plugin and a VST3 host (Docker): crates/push-device/plugin/build.sh test
cargo test -p push-screen   # files shared with the hook, in Rust: the steps recorded from Go. USB and a full disk only in Docker: scripts/rust-program.sh --test push-screen
crates/plugin-link/build.sh --test   # the live link in front of a plugin, with a made-up plugin (Docker). OUT in place of --test builds it
make -C hacks/push-manager test-drives   # Files on made-up USB drives: pulled out, full, mounted in a folder (Docker)
make -C hacks/push-manager test-live   # Live comes back when Push Manager is killed in a restart, or push3 hangs (Docker)
make -C hacks/push-manager test-rust   # push-manager's tests, on this computer's processor (Docker). As x86-64, as on the Push: test-rust-push (make test-all runs both)
crates/push-screen/tests/hook.sh   # push-screen against the real hook: shows our picture, holds the buttons (Docker). After make -C hacks/push-display rust also with that file
```

`bridge/` holds our patches to yabridge 5.1.1 (Windows plugins), so that a plugin's process that ends never takes Live with it. No source of yabridge and no program goes into the repo. After a change of a patch: `bridge/build.sh OUT`, then `bridge/test.sh OUT` (Docker, about 20 minutes). See [bridge/README.md](bridge/README.md).

Tests and builds in Docker get their files as a copy (`scripts/box.sh`, tar on stdin), never from a
mounted repo: on a Mac a mounted folder shows old state for a moment after a change, so a test could
say ok to old files.

### Deploy
```bash
./scripts/install.sh                              # deploy all enabled hacks (pre-built)
./scripts/install.sh --hack push-manager --build  # build from source then deploy
./scripts/install.sh --repair                     # after an AbletonOS update
./scripts/uninstall.sh                            # remove all hacks + services
./scripts/uninstall.sh --purge                    # also delete /data/push-hack/ data
hacks/push-display/deploy.sh                      # standalone push-display re-deploy
```

### Discovery
```bash
./scripts/discover.sh                    # probe Push OS, print filesystem map
```

## Architecture

Full write-up (framework layer, hack structure convention, the table of
shared crates, and each core hack's file-by-file layout) lives in
[docs/architecture.md](docs/architecture.md). HTTP routes and wire protocols
live in [docs/api-reference.md](docs/api-reference.md). This file keeps only
the rules that must not be violated.

**Push Display OS-update freeze:** an Ableton OS update flashes co-processor
firmware over the same USB/libusb path the push-display hook interposes.
With the hook loaded, this hangs the device mid-update (blank screen,
dead buttons). An in-process kill-switch does not work: an LD_PRELOAD
interposition cannot be removed from a running process, and by the time any
update signal appears, Push3 is already the hooked process flashing
firmware. **The hook must be absent from the Push app that starts the
update.** Two ways: **Prepare for update**, then a power cycle (recommended,
not yet seen with a real AbletonOS update), or
`./scripts/uninstall.sh` (the sure way), then a power cycle too. After the
update: `./scripts/install.sh --repair` if you used Prepare,
`./scripts/install.sh` if you uninstalled. See `hacks/push-display/README.md`.

## Safe start

Before each start of the Push app, `hacks/push-display/start-guard` decides if
the hook is loaded. `guard-watch` tells healthy starts from crash loops. State:
text files in `/data/push-hack/hacks/push-display/guard/` (table in
[docs/push3-internals.md](docs/push3-internals.md), "Safe start"). Rules that
must not break:

- Nothing in the startup path may delay or stop Live. The guard is run, never
  sourced, under `timeout`. The watcher holds no pipe of the guard.
- Every error in the guard means a start without the hook. No `timeout` program
  on the Push: no line in `push3` at all.
- **Never a wrong "ready for the update".** "Ready" and "Uninstall complete" are
  said only after a look at the running Push3 (`/proc/<n>/maps` and `environ`):
  a file only says what the next start does. "Ready" needs all of: `off=update`,
  a quiet start, a running Push3, no hook in any Push3. Cannot be read: not ready.
  One place decides (`prepared` in `daemon/src/safestart/mod.rs`), pages only show its word, and
  only from a fresh answer (`safeReady` in `app.js`).
- **Never a text that says no AbletonOS update comes.** `safestart/offer.rs` knows of one only
  from the words in Ableton's logs. It reads only, never the updater's socket, D-Bus or server, and
  shows no text from a log. While an update runs, `turns.rs` refuses every turn but `Recover`: new
  risky work must take a turn.
- The line in `push3` stays one line that ends in `# push_hook`, so old
  uninstallers still remove it. Only the exact hook path is accepted.
- `service.initd start` runs at boot, before push3 (S20, push3 is S21; S99 without
  `update-rc.d`), and only changes the file. It must work in both orders. It never restarts
  Push3: a system update can be running. Only `apply`, `restart` and `stop` do.
- `push3` is changed only through `service.initd`, as a whole new file (copy,
  check, `mv`). Never edit it in place, and never from Push Manager.
- The watcher finds Live and the Push app by their command line. The `comm` of
  Live is `MainThread`.
- Our own restarts of the Push app write the planned note first
  (`start-guard planned`). Else they count as failed starts.
- Prepare writes `off=update` last. A power cut in the middle leaves the screen
  on and a way back.
- `enabled-hacks` is never remade from "all off": an existing list is never
  rebuilt, and none is made while no hack has a service.
- A new AbletonOS version goes into `known-os` only after the checks on a real
  Push were done on that version (design, "Tests", "On the Push"), with the
  watcher finding Live and Push3.
- **Release gate:** before a release lists a version in `known-os`, a real Push
  with that version and our screen on had one normal power on, with `guard/starts`
  back at 0 after it, and one switch to controller mode and back. Normal use
  counts. Ask for no extra power cycles. 3.23 was listed without a look at
  controller mode.
- **Release gate:** no public release may change Ableton's code, on the disk or in
  memory. The hook sets one value (`hook/src/plugins.py`): only `_faceless` of `BrowserComponent`
  objects. Never replace or wrap a method, class or code object of the Push app, and
  never touch `Push2.push2.Push2`.
- Scripts that run on the Push work in dash and BusyBox sh: no arrays, no
  `[[ ]]`, no `local`. Tests: `make -C hacks/push-display test-guard`,
  `make test-scripts`. Tests never contact a Push.

## Push Hack self-update

push-manager can install a newer Push Hack release (`hacks/push-manager/daemon/src/update/`; flow in the push-manager README, "Push Hack update"). Rules that must not break:

- It writes only `push-manager`, `push-catalog`, `push_hook.so` and the start check (`push-display/start-guard`, `guard-watch`, `known-os`) under `/data/push-hack/hacks/<id>/`, the one folder `Remote Scripts/PushHack` in Live's User Library (the PushHack Remote Script, swapped as a whole, old copy kept in `/data/push-hack/update/remote-script.prev`), and its own files under `/data/push-hack/update/`. Never `/etc`, never a catalog hack, never `hack.json`, never another folder in the User Library (an old `PushHackBrowser` is only reported, never removed, unless the user presses Remove). A change that needs `/etc` needs a higher layout number, see the next point.
- **The layout number** (`"layout"` in `releasemeta.json`, the one place) stands for what our scripts put in `/etc`. `install.sh`, `--repair` and `deploy.sh` write it as the last line of our three service scripts (`# push-hack-layout: 1`), `package-release.sh` into the signed manifest. The Push takes the lowest number of its three scripts; a missing script, no line or a damaged line is 0 (`update/layout.rs`). Smaller than the manifest's: the bar says "This version needs the installer on a computer", and nothing is installed. A manifest without the number is refused.
- Raise the number by one only when a release needs something new in `/etc`. It never goes down: `sign-release.sh` compares it with all earlier release tags. New service scripts must still run the programs of the release before, because `--repair` copies no programs. The line stays the last one in the script, so a script that was cut while it was copied has no number.
- Without an update address (`UPDATE_URL` in `brand.env` is empty) it makes no request, and offers and installs nothing, not even a release from the `state.json` of another build. Nothing in `settings.json` replaces it: user `ableton` can write that file.
- **Only signed releases.** `update/sign.rs` checks the signature of `manifest.json` before the JSON is read, with keys built in from `keys/*.pub`. `Checker::vet` is the one way to a manifest, for the bar and for the install, and the install asks it again. No setting, header, empty key list or parse error may skip it: every doubt is a refusal. Without keys (now) every update is refused. Never a private key in the repo, but for the `test-only-*` ones in `update/tests/sign/`, which normal builds refuse.
- The saved verdict on a release counts only for the version of Push Manager that made it. Another version looks again.
- A signed release must have the version of the list, be newer than the installed one, and not be older than `highest` in `release-state.json`. The old `state.json` is never read.
- Bench builds (`PUSH_HACK_VERSION` ends in `-bench`) have their own address and key (`PUSH_HACK_UPDATE_URL`, `PUSH_HACK_RELEASE_KEYS`) and their own state file. Bench and normal builds refuse each other's releases. `install.sh` stops on one without `--bench`, and `scripts/test/programs_test.sh` fails if one is committed. Never commit or publish one.
- The order of the swap is fixed in code (`ORDER` in `swap.rs`), never taken from the manifest: a file goes in after the files it reads (hook, `known-os`, `guard-watch`, `start-guard`), and `push-manager` last. The way back is the other way round. Each step is in `pending.json` before it is done, so a power cut at any point ends with all old or all new files, also a cut in the way back.
- After a cut, the running version decides (`recover` in `finish.rs`): the target version runs = all is new, the old version runs = put the old files back. Any other version = something else was installed since: drop the record, touch no file. Each script that copies files of ours to the Push calls `drop_update_record` (`lib/common.sh`) before the first copy.
- If an old file cannot be put back, the record stays, and the result says so. A damaged record is renamed to `pending.json.bad`.
- An old `start-guard` can run a new `guard-watch`. So a new `guard-watch` must work with the `start-guard` of the release before.
- `start-guard` and `guard-watch` must pass `sh -n` before anything is swapped. A release has all three start check files or none. The updater never touches `push-display/guard/`.
- It never restarts Push3 (that ends the Live session). A new `push_hook.so` loads at the next Push3 restart.
- The helper runs from the old binary (`push-manager.prev`). The new binary is only trusted after it answers with the target `hack_version`.
- A release must keep `-version` printing the release number, and `/api/status` returning `hack_version`. An update checks both.

## USB-A port safety

**Fix (in `crates/push-midi/src/settle.rs`):** `wait_settled()` defers all `/dev/snd` access until uptime ≥ 30s. Opening ALSA seq during the cold-boot USB-A enumeration window (~3–15s) wedges the port permanently until power-cycle. HTTP server starts immediately; MIDI/LED/Shadow-UI come online ~30s after cold boot.

**Recovery if wedged:** full power-cycle (hold until off, wait 15s, power on with device attached).

**Testing gotcha:** wedge reproduces only on cold power-on, never on warm `reboot`. Always test with `poweroff` + manual power-on.

## On Push (deployed layout) and Push 3 key facts

See [docs/architecture.md](docs/architecture.md) for the deployed directory
layout (`/data/push-hack/...`) and Push 3 hardware/OS facts (SSH access,
writable paths, MIDI routing, button map, LED colors).

## Drawing text — ASCII only

`push-draw` draws text with two small bitmap fonts, which have **no glyph beyond
ASCII**: an em-dash, an ellipsis, an accent or a smart quote all draw as a
missing-glyph box on the panel. Comments and docs are free to use whatever;
**strings that reach the screen are not**.

This is easy to get wrong because it is invisible everywhere except the hardware
— nothing errors, nothing logs, the frame rate stays healthy.

- `text::truncate` marks a cut with `"..."`. It was `U+2026` until **2026-08-17**, and
  every cut filename in push-manager's browser drew a box on the panel. A test asserts
  that every output byte is printable ASCII.
- Truncated strings are now 2 characters shorter than before, since the marker is
  3 characters rather than 1. Accepted deliberately.
- `text::width` counts **bytes** while `truncate` counts **characters**. They agree on
  ASCII, which is the only thing that renders — but a multibyte string measures
  wider than it draws. Known inconsistency, not yet resolved.

## Display-owning hacks

Any hack that wants to draw on Push 3's screen (not just push-manager itself)
**must** go through push-manager's `/api/display/*` HTTP API — never mmap the
shared-memory framebuffer directly. push-manager is the sole shm writer and
push-display (the LD_PRELOAD hook) is the sole reader; that single-writer
discipline is what keeps the shm protocol from racing. Moving that ownership
into push-display itself was considered and rejected — push-display is
injected directly into the `Push3` process, and running an HTTP listener (or
any new surface) inside a component whose failure mode is a frozen screen is
a much bigger blast-radius change than it sounds, versus push-manager's HTTP
server which is a normal, separate, restartable process. The interface is
plain HTTP, called like any other client: `POST /api/display/mode` to
enter/exit takeover, `POST /api/display/image` to push frames.

**A hack that takes the whole surface (screen, buttons and pads) is an app
of Push Hack Home** (push-manager's switcher, `daemon/src/screen/surface.rs`): it declares
`"surface": {"label", "color"}` in `hack.json`, holds a session through
`push_app::run`, and draws only between focus and blur. It must not
open itself with a button combination: every hack hears every press, and
Riffs' Shift + Set collided with push-manager's own `browser_open` chord
(two programs drawing on one screen, seen on device 2026-10-17). Shift +
Help belongs to push-manager, and so does Help alone while Home or an
app owns the surface (back to Live), and Help held 0.5 s anywhere (Home). While Home or an app owns the surface,
push-manager refuses (409) `/api/display/mode`, `/api/midi/filter` and
frames from anyone but the owning app (`X-Push-Hack-App` header). Behaviour: push-manager's README,
"Push Hack Home".

**The device view:** an app with Live devices (`hack.json`
`surface.device_view` + `live_devices`) stands in for Push's device view while
one of its devices is selected and Push shows that view (push-manager
`screen/devview.rs`, README "The device view"). Push's view is read from Push3's
own lights on its output port, never from presses alone: the press reaches
Push3 and push-manager at once, and an app taking the buttons before Push3
read it left Push in its old view (seen on device). A light value of 0 is a
repaint, not a view. It never takes the surface from Home, a user-opened
app, the Shadow UI or an old hack.

**The plugin's window on the Push:** with a plugin selected and Push's device view
shown, a second press of Device View gives the screen to the add-on that shows the
plugin's own window (Plugin Window, `"plugin_view": true` under `surface` in its
`hack.json`). Push Manager shows nothing itself: it finds the plugin, opens its window,
runs the window program, and gives the add-on the screen and a part of the pads
(push-manager `screen/window.rs`, `screen/window/host.rs`, README "The plugin's window
on the Push"). Rules:

- It is a layout on that button. Never a tab, never an entry of Home, never a
  button combination. An app's device view comes first. Without such an add-on, the
  press is Push's alone.
- What the user sees and touches is the add-on's: the picture, the pointer, the pads,
  the knobs, a mouse. Never put that back into Push Manager.
- The pads' region is set only when the `push_hook.so` that the running Push3 has
  loaded has the text `push_hook can: pad region` (`screen/window/hook.rs`). Else
  all pads stay with Live.
- The add-on gets the window only through `/api/window/*` (`screen/window/host.rs`),
  and only while it shows the window of the selected plugin (409 else). It never names
  a plugin or a device: we take the selection. It can say `rest`, never end a window.
  When it loses the surface, we say `rest` for it. Its picture is a file of our
  process that it only reads.
- It is the window of the plugin that plays in Live (Edit live). Never a second
  copy, never a screen of our own (`plugins/window/push.rs`).
- A plugin's window is never closed under a menu or a question of the plugin. The
  window program is asked (`rest`, `close`), sends Escape, and goes by itself when
  nothing lies over the window. Push Manager ends it only when Live or the device
  is gone, or when the program itself is lost (no window in time, no sign of life,
  too much memory). "Gone" is only what a look says (no such process, no such
  file), never a look that failed.
- A window on the Push is never put away while its program runs. Another window, on
  the Push or in a page, comes only after its end, and a page gets none while the
  Push shows one (`push_away` in `plugins/window/push.rs`).
- A menu or a question of the plugin is a window of its own on Live's screen. It is
  shown, and the mouse reaches it. Beside it is Live's own window: never shown, and
  no click goes there (`Reach` in `window/src/mirror/push.rs`). Before a click on a
  menu, the program looks again if the menu is still there, and before each click
  it asks X where the mouse is (`points`): X keeps the mouse inside of the output
  that the pace switched on, so that output is as large as all that the mouse
  reaches (`pace_for`).
- The Push's window manager (xfwm4) keeps its windows below the plugin's window. For
  such a window of the plugin, only our own window (the link's) gets a hole
  (`uncover`). Never change the stack, and never another program's window. What
  showed on the screen when the window program came is Live's, never the plugin's,
  but for a window that says the plugin's own process (`is_plugins`). Live's process
  is the other end of the link's socket, never a guess.
- The add-on gets the screen only when the running Push3 has the hook loaded
  (`safestart::hook::hook_in`). While it has it, nobody else draws, and an old hack
  that takes screen or buttons ends it first (`window_gives_way`).
- Locks: the surface first, then the host's. Nobody waits for a route, for Live
  or for the disk with one of them.
- Push Manager never opens `/dev/input`. The add-on reads a mouse on the USB port and
  holds it alone (`push_midi::mouse`, `EVIOCGRAB`), for as long as it runs: X takes
  every mouse, and a click would go to Live's own window, which nobody sees. A mouse
  that cannot be held is not read. Only the device that is a mouse is held, never a
  keyboard. Nothing there is opened in the first 30 s after power on (`wait_settled`).
- A finger on a pad is no button and no knob: with MPE it has a MIDI channel of its
  own, and says there how far up its pad it is with the number of knob 4. Buttons,
  knobs and the touch strip are on the first channel (`fixed` in `screen/midi.rs`,
  `hear` in `push-app`).

**Watching the screen:** `GET /api/display/mirror` (a canvas page; frames from
`/api/display/mirror/frame`) shows what the panel really shows, Live's own UI
included. Its source is the hook's `mirror` file: the hook is the only writer,
push-manager maps it read-only. `/api/display/screenshot` reads `framebuf` and is
stale in passthrough. Needs a Push3 restart to load a new `push_hook.so`.

This means **display-owning hacks have a hard runtime dependency on
push-manager + push-display also being installed and running** — declare it
explicitly:
- State it in the hack's `hack.json` description and README.
- In Rust, `push_app::run` watches the dependency for you (`push-app/src/screen.rs`, `home.rs`). In another language, add a dependency-watcher that polls `GET /api/display/status`
  (`{"connected": bool}`) at startup and periodically, logging a clear,
  state-transition-only warning distinguishing "push-manager unreachable"
  from "push-manager up but push-display's framebuffer not connected".
  `connected` is only the file, which stays when a start leaves the hook out:
  ask `GET /api/safestart` too (`screen` is `off`).
  Without this, a hack that silently no-ops every display call because a
  dependency isn't installed is very hard to diagnose from the logs.

## Harmony between hacks

A hack that plays chords or a key can tell other hacks about it with Push
Hack Harmony (`push_app::harmony`, spec in
[docs/harmony-sync.md](docs/harmony-sync.md)). Keep to its rules:

- A sender opens a readable port named `<App> Harmony` and sends only the
  SysEx messages there, never on its note port.
- A follower opens its own writable port, connects it to every
  `* Harmony` port except its own, and tries again every few seconds (the
  kernel gives a restarted app the same client number, so subscribe again
  and treat EBUSY as "still connected"). `push_midi::listen_all` with
  `harmony::Follower` does all of this.
- Announce a change `delta` clock pulses before it happens; both sides
  count Live's clock from the same Start.
- A hack that must keep playing while another app has the surface needs an
  explicit, off-by-default setting for it (Stacks: "plays when
  closed"). Parked stays the default.

## Audio from hacks

A new add-on with sound shows its instruments and effects to Live as devices (`push-device`, next section but one). The Rust crates have no part for the audio bus.
Older hacks in Go send their sound over the bus (`core/audiobus` of the original project) to the service push-audio-loopback. It sends it to Live over Ableton Link Audio (the default) or through the loopback card.
Details and the wire format: [docs/audio-bus.md](docs/audio-bus.md). Link Audio facts for the Push (stamps, glibc 2.35, no `/lib64`): [docs/push3-internals.md](docs/push3-internals.md).

## PushHack Remote Script

One Live Remote Script serves every hack (`remote-script/PushHack/`; reference:
[docs/pushhack-remote-script.md](docs/pushhack-remote-script.md)). Rules:

- A hack that needs Live (tempo, clips, devices, selection, loading presets)
  talks to PushHack. **Never ship a Remote Script of your own.** Use topics, not a
  polling loop: every call runs on Live's engine thread.
- Pure Python outside `PushHack.py`: no `import Live` at module top level, so
  `make test-remote-script` runs on any computer (Live uses Python 3.11 on AbletonOS 3 and 3.14 on 4.2).
  Import Live inside the function that needs it.
- A test must never open `/tmp/push-hack.sock`, port 7704 or the old arrangement
  socket on a computer where Live runs: the script deletes an existing socket file
  before it binds. Give tests their own path or port.
- Bump `SCRIPT_VERSION` in `protocol.py` when the script changes. Check a new
  namespace on a Push with real Live (`debug.dir` lists what this Live has) before
  you call it done: Live needs a restart to load a changed script.
- A release carries the script in its manifest (`releasemeta.json`
  `include_remote_script`, default true). A device on 0.1.15-alpha cannot update to a
  release that carries it; it needs `install.sh` once.
- There is one protocol: JSON lines. The old text commands and the old arrangement
  socket were removed in script 0.4.0 (a text client gets `old_protocol`). Do not add
  them back.
- Tracks are never deleted by the script. Hardware settings (brightness, pad curves)
  are out of scope.

## Live devices from hacks

A hack that wants its engines in Live as devices uses the crate `push-device`
(guide: [docs/live-devices.md](docs/live-devices.md)). Rules:

- The engine stays in the hack's process. Live loads only the `livedevice`
  plugin (`crates/push-device/plugin/livedevice.so`, one binary for every hack, built
  into the hack, installed as `/data/.vst3/<Name>.vst3` by `start`). Never ship a
  plugin of your own for this. A change under `crates/push-device/plugin/source/`
  means: run `crates/push-device/plugin/build.sh` and commit the new
  `livedevice.so` in the same commit, as for `push_hook.so`. Sets have its number:
  `scripts/test/contract_test.sh` compares it byte for byte.
- `Sound::process` runs on a realtime thread at Live's audio priority: no
  blocking, no logging, no file access, no new memory. The plugin waits
  half a block, then plays silence.
- A class UID never changes: Live saves it in every Set. The start value of a `Param` is
  the engine's real one: Live sends it into the device on load.
- Push pages a plugin's parameters 8 at a time ("Bank N"). `Class::new` fills
  the pages. List a parameter only once (Live keeps a value per entry).
- Live on Push has no slot for a MIDI-effect plugin (13.0b25 scans one as an
  audio effect). Use the kind `Midi` and Live's *MIDI From*.
- Live scans plugins only when it starts. On a device, restart it with
  `scripts/restart-live.sh`, never `killall Live` alone. Do not
  remove a plugin that the open Set has used: Live crashes when it recovers
  the Set. For the same reason the class file lives inside the bundle. An add-on never
  removes its bundle. `push-catalog remove` does, on the user's yes (`docs/live-devices.md`).
- A rack or a plugin of the user is never written over, also not one with our name
  (`is_ours`, `is_theirs` in `push-device/src/files.rs`).

## Installing plugins (the Plugins page)

Push Manager installs VST3 plugins with their presets (`hacks/push-manager/daemon/src/plugins/`; how it works: [docs/architecture.md](docs/architecture.md), "How plugins are installed").
Rules that must not break:

- Never delete, move or change a plugin or preset that `state.json` does not list, or
  whose hash changed. It is the user's. The one exception is **Manage**: after the user's
  yes, their copy is moved to `/data/push-hack/plugins/replaced/`. Nothing in that folder
  is ever deleted or overwritten.
- Live is restarted only when the user presses it (**Restart Live**, or the VST3 scanning
  switch). No job, timer or retry restarts it. The page never sends such a request again
  by itself.
- While Live is stopped, plugins are only hashed and renamed, 20 seconds at most. No
  download, no copy, no big delete. A plugin that is in `/data/.vst3` already is replaced
  or removed only in that time.
- **One owner.** (`daemon/src/owner.rs`.) The worker holds `/data/push-hack/plugins/owner.lock` (`flock`) before it
  reads or writes anything of plugins, racks or plugin folders, until it ends. One thing at a time:
  jobs, restarts of Live, updates and Prepare ask for the turn, `daemon/src/turns.rs`.
- **Live link** (`daemon/src/plugins/links.rs`, `crates/plugin-link`): on for each plugin in `state.json`, only "off" is
  stored. Off for a plugin copied by hand, never by itself for a bundle with `livedevice.json`. Trouble with the link never
  keeps a plugin out. In and out is one
  `RENAME_EXCHANGE` while Live is stopped, never two renames. The maker's bundle never changes: it is in
  `.vst3` or in `.vst3-linked`. Ours is ours only when all its files have the hash in its `link.txt`.
  Else never touch it. Before plugins change, ours goes out (`links_out`); if that fails, no plugin
  changes. In `plugin-link`: nothing of ours in `process()`, no panic to Live, and if the real plugin is
  missing, `ModuleEntry` says no. After a change there: `make -C hacks/push-manager plugin-link build`, and
  commit `plugin-link.so`, `push-manager` and both `.sources` files. `lib/links-out.sh` (uninstall) has the same rule for what is ours: change both.
- **Windows plugins** (`daemon/src/plugins/windows.rs`, `daemon/src/winplugins/`): off by default. The
  switch is `/data/push-hack/plugins/windows.json`, damaged or missing = off. A bundle is ours for Windows
  only with `Contents/push-hack-windows` in it. Off moves them to `staged/`, only while Live is stopped.
  Wine is deleted only when none of them is in `/data/.vst3/` and its server has ended by itself. Wine and
  yabridge: `/data/push-hack/windows-plugins/{runtime,prefix}`, link `/data/.local/share/yabridge`, never
  over another one. Never `wineserver -k`, never a kill of a process group with Wine in it: the plugins of
  the open Set use the same server. All that can start Wine goes through `winplugins::run_beside`.
  User ableton can change the Windows drive and `/data/.local`: as root go through no link there (`Folder`). `lib/links-out.sh` (`uninstall.sh --purge`) knows them by the same file: change both.
  A silent plugin sleeps (`bridge/README.md`, patch 25). A new call to a plugin that only asks goes into `only_asks`
  only when it is sure: a call that is missing there wakes the plugin, a wrong one there loses sound. The off switch is
  a file in `windows-plugins/awake/`, never `yabridge.toml`.
  A plugin gets DXVK only while `windows-plugins/vulkan-works` is there, and only Push Manager's look at the
  driver (`look_at_vulkan`) makes that file. Wine's set-up and installers always get Wine's own Direct3D.
- No new field in `state.json`: an older release drops it at the first save. New things get a file
  of their own.
- The makers' own preset files outside the User Library (`plugins/originals.rs`) are ours only when `originals.json`
  lists them with their hash. The record is written before the file gets its name, no file is ever replaced.
- All stops and starts of Live for this go through `daemon/src/live/`. The rules are
  at the top of `live/guard.rs`. It writes the marker `/data/push-hack/plugins/live-stopped` before the stop and
  removes it when Live runs.
  At push-manager's start, the marker means: start Live if it does not run.
- **No marker or no guard, no stop.** The guard is a second process of the owner
  (name `pm-live`), in its own session. It starts Live when
  push-manager dies or hangs while Live is stopped. Its rules are at the top of
  `live/guard.rs`. Never run `push3` past it: it must know the number of each script
  before the script runs, or two Lives can start.
- **A stop is done when we have looked, never when `push3 stop` says so.** The number and
  start time of each old process (Live, Push3, launcher, and Ableton's programs below
  them) are in the marker before the stop. Nothing changes and nothing starts while one of
  the stack is there. After 30 seconds only those in the marker, and Ableton's programs below them,
  get a `kill -9`: the launcher first. Then 5 seconds of pause before a start, whoever starts. An old one
  never counts as "Live runs".
- **Never a kill on a guess.** Number and start time are unique only in one boot, so the
  marker has the boot id. No boot id in it, or another one: Live was stopped, but the
  numbers do not count. Right before each `kill -9`, number, start time and command line
  must be what we wrote down. A child is known by its parent, never by its name
  alone, and only programs in `/opt/push3/` count: never kill wineserver or a helper of a
  plugin.
- **The window of a Windows plugin** has a Wine folder and a wineserver of its own
  (`daemon/src/plugins/window/wine.rs`). Only processes with exactly that `WINEPREFIX` may be held or
  ended, by pidfd. Never start one of them in Live's folder. What the plugin stored in this registry
  reaches Live's only while Live is stopped (`registry.rs`). It never holds the start of Live.
- **The window of an installer** (`daemon/src/plugins/window/setup.rs`) is the other way round: the installer
  must write into Live's Wine folder. It goes through `run_beside`, on a screen and a Wine desktop of its
  own, never on Live's `DISPLAY`. Only programs of its job are ended (`winplugins::run::ours`), none is
  held. It never holds the turn: a restart of Live ends it (`Owner::clear_the_way`).
- push-manager finds the marker at its start, and the old launcher and any Live run: Live
  was never stopped. End nothing, a Set may be open. Only a `push3 stop` that still hangs
  is ended first, else it ends Live later.
- **A start is done when a new `/opt/push3/Live` is there, and 3 seconds later still.** Not
  the launcher, and not the exit code of `push3 start`: that is 0 before Live runs. While
  the launcher lives, no second start. After we gave up, Push Manager looks again: if Live
  came late, the message and the marker go.
- The look is at the exact command line of each process (`live/look.rs`), never a search for a text in it.
- **Live gets what a boot gives it** (`daemon/src/run.rs`): nice 0, no ignored signal, limits
  of init, umask 022, own session, environment of the boot. push-manager runs at nice 19
  with SIGINT ignored, and a plain child inherits both. Seen on the Push on 2026-12-24: all
  of Live at nice 19. Each new way to start Live from push-manager must go through this.
- Nothing that Live reads changes later than 60 seconds after the old Live is gone: from
  180 seconds after the stop on, the guard may start Live. Look at the time right before
  each rename.
- No start while the system goes down (init is `init [0]` or `init [6]`).
- `push3` runs with a limit (30 seconds) and its output goes to a file, never to a pipe:
  a child that keeps a pipe open would hold us.
- A rack in our folders is ours only if `.pluginracks` lists it **and** no plugin state is
  in it (`daemon/src/racks/`). Else the user saved it: never write over it, never
  delete it, take it off the list. An empty file is ours. A file that the disk cannot read
  stays as it is, on the list.
- `Preferences.cfg` is read again when Live is stopped, and only that content gets the new
  flag. Files of the user are replaced with `whole::write` (sync, then rename).
- No plugins and no presets in this repo or its releases. A recipe has a fixed version,
  size and SHA-256, and the maker's own `https` address
  ([docs/plugin-recipes.md](docs/plugin-recipes.md)).

## The program of Push Manager

One program, in Rust (`hacks/push-manager/daemon/`; how it works: [docs/architecture.md](docs/architecture.md),
"The Rust program"). It runs as a watcher (opens port 7701, starts the worker, sleeps: `watch.rs`) and a worker that does all.
Rules that must not break:

- After a change of what it is built from (list: `scripts/program-sources.sh`): run `make -C hacks/push-manager`, and
  commit `push-manager` and `push-manager.sources` in the same commit.
  A built program cannot be merged: build it again after a merge.
- `files/place.rs` is the only way to a file of the user. No other code opens,
  renames or deletes by a path that came from a request.
- Blocking work of the file routes goes through `files/drives.rs`, never through `web::work` directly:
  a drive that hangs must not take the threads of the others. Files that stay open between two works
  are `Opened`: to close one can hang too.
- **The screen has one owner**, the worker (`daemon/src/screen/`). Only it draws, writes
  `midiflt` and `midipass`, and opens `/dev/snd`. It never opens `/dev/input`: a mouse is the add-on's. When it ends, the watcher only writes "off" into the files that are
  there, and takes a region of pads out of `midipass` (`free_screen`), so that Live has its buttons and screen at once.
- In `daemon/src/screen/`: never sleep or wait with the lock of the surface, and never take it while a lock of
  the list is held. A lock in a `match` or `if let` lives until its end.
- The worker is called `pm-parts`, as `argv[0]` and as `comm`. Its command line never contains
  `push-manager`: `/api/stats` and scripts find programs by that text.
- Before a commit of a new program: `make -C hacks/push-manager test-rust` (Docker). Tests and clippy keep
  their build in Docker volumes, so no stage builds twice. `scripts/rust-program.sh --forget` removes it.

## Adding a New Hack

New optional hacks live in their **own repo** (`push-hack-<id>`), not in
`hacks/`. `hacks/` holds only the three core hacks.

1. New repo with `hack.json`, `Cargo.toml`, `src/`, built for `x86_64-unknown-linux-musl`. A hack that needs Live uses the PushHack Remote Script (see above); it does not bring its own.
2. `Cargo.toml` names `push-app`, `push-draw` and `push-midi` of this repo, all with the same `rev`
3. Test on device: `make build`, `scp` binary + `hack.json` to `/data/push-hack/hacks/<id>/`, run it over SSH
4. Publish: `v*` tag release workflow + entry in `catalog/catalog.json` (see `catalog/PUBLISHING.md`)

See [docs/adding-a-hack.md](docs/adding-a-hack.md) for the full walkthrough
with examples, and [crates/push-app/README.md](crates/push-app/README.md).

Local testing does not assign a port for you — put any free port `>= 7711`
in `hack.json`. That value only matters for
local testing: once you publish the hack to the catalog, `push-catalog
install` overwrites it with a dynamically assigned one on every install
(see `catalog/schema.md`).

### Ports

- 7701 = push-manager, 7702 = push-catalog. Fixed, never reassigned.
- 7705 = push-manager too, for the page of a plugin's window, open only while such a window is.
- 7701–7710 is reserved for the framework as a block (also covers
  PushHack's fixed `127.0.0.1:7704` Remote Script socket). Do not assign a
  hack a port in this range.
- 7711+ is for catalog hacks. `push-catalog install` assigns these
  automatically — do not hardcode a port in a hack's own `hack.json`.

## Releases

This project uses Semantic Versioning for the repo as a whole (not
`hack.json`'s per-hack `version` field, which is separate and unrelated).
Tags are `vMAJOR.MINOR.PATCH[-alpha|-beta|-rc.N]`.

Update [CHANGELOG.md](CHANGELOG.md) in the same commit as the tagged code,
retitling `## [Unreleased]` to the new version and dating it.

A release is built and signed on the owner's Mac. Only the owner tags, signs and
publishes:

1. Tag the release commit with `v` plus `VERSION`, and push the tag to our own repo.
2. The tag starts `.github/workflows/release.yml`. It runs the tests, builds the
   release with `scripts/package-release.sh`, and shows one number: the SHA-256 of the
   sorted list of file hashes. It can only read the repo. It publishes nothing, and no
   key is at GitHub. Its actions are pinned by commit hash.
3. `EXPECT=<number> scripts/sign-release.sh` on the Mac clones the tag into a private
   temp folder and builds, checks and signs only there. It stops
   if the number differs, and signs `dist/manifest.json` with `minisign`, which asks for
   the password itself. It uploads nothing and prints the next steps. All it checks:
   [docs/scripts.md](docs/scripts.md).
4. The owner makes a draft release in the browser, adds the files, and publishes. A
   tag with `-` in it is a pre-release.

Push Manager refuses a release that is not signed with a key from `keys/`. No script
and no workflow may publish, or read a password. Raise `layout` in
`releasemeta.json` when a release needs something new under `/etc`
(init.d scripts, udev rules, the `push3` patch): the on-device update then
asks for `install.sh` on every Push that has an older layout (see "Push Hack
self-update").

## Reference Docs

`docs/` holds architecture, API, and Push hardware/OS references; each hack also documents itself in its own folder README.

Framework and API (`docs/`):
- `docs/architecture.md` — framework layer, hack structure convention, shared crates, per-hack file layout, deployed directory layout, Push 3 hardware/OS facts
- `docs/api-reference.md` — HTTP routes for push-manager and push-catalog, the RemotePanel contract, the push-display shared-memory protocol
- `docs/vst3-on-push3.md` — VST3 plugins in Live on Push 3: the Plugins page, install by hand, presets, the scan flag, `scripts/VST/`
- `docs/plugin-recipes.md` — write a recipe, so that the Plugins page can install one more plugin
- `docs/live-devices.md` — `crates/push-device`: a hack's engines as Live devices (the plugin, the block protocol, banks, MIDI devices, tests, measured Live facts)
- `docs/pushhack-remote-script.md` — PushHack Remote Script: how a hack connects to Live (JSON over `127.0.0.1:7704` or `/tmp/push-hack.sock`), references, every namespace and topic, error codes
- `docs/harmony-sync.md` — Push Hack Harmony: how one hack tells others what it plays over MIDI (ports, the SysEx message, timing), and how a follower uses it
- `docs/stick-and-mouse.md` — `push_midi::stick` and `push_midi::mouse`: one pad as a pointing stick, a mouse on the USB port, with what was measured on a Push
- `docs/scripts.md` — every flag for `discover.sh`, `install.sh`, `uninstall.sh`, `package-release.sh`, `sign-release.sh`, and `hacks/push-display/deploy.sh`
- `docs/adding-a-hack.md` — full walkthrough for a new hack: folder layout, examples, port rules, the shared crates

Push hardware / OS (`docs/`):
- `docs/push3-internals.md` — OS, filesystem, XMOS USB protocol, display, MIDI routing
- `docs/push3-button-map.md` — Push 3 button/encoder MIDI map
- `docs/push3-led-colors.md` — full 128-entry LED color palette
- `docs/push3-assets.md` — Push UI image assets (`/api/assets/<path>`)

Per-hack (in each hack folder):
- `hacks/push-manager/README.md` — full API reference, features, display control, MIDI monitor
- `hacks/push-display/README.md` — LD_PRELOAD display/MIDI hook, shared-memory layout, build/deploy
- `hacks/push-catalog/README.md` — on-device installer API, how the catalog install flow works
- `catalog/ARCHITECTURE.md`, `catalog/schema.md`, `catalog/PUBLISHING.md` — the store's catalog model and how to publish a hack into it

Local-only research notes live in `discovery/` (gitignored, not shipped)
