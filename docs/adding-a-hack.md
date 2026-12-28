# Adding a new hack

Users read **add-on** for what this page, the code and the file names call a **hack**: the pages, the
screen of the Push and the manual say "add-on". Write "add-on" in texts that a user reads. The names
`hack.json` and `/data/push-hack/hacks/` stay.

This page shows how to make a new optional hack. Each optional hack lives
in its own GitHub repository (for example `push-hack-<id>`), and users
install it through Push Catalog. The `hacks/` folder of this repo
holds only the three core hacks: push-manager, push-display, and
push-catalog.

For the `hack.json` and `service.initd` field reference, see
[architecture.md's "Hack structure"](architecture.md#hack-structure-hackshack-id).
For the list of published hacks, see
[catalog/catalog.json](../catalog/catalog.json).

## Create the repository

1. Create a new repository, for example `push-hack-my-hack`, with a `src/`
   folder.

2. Create `hack.json` in the repository root:

   ```json
   {
     "id": "my-hack",
     "name": "My Hack",
     "version": "0.1.0",
     "binary": "my-hack",
     "port": 7711
   }
   ```

3. Create a `Makefile` in the repository root:

   ```makefile
   all:
   	cd src && CGO_ENABLED=0 GOOS=linux GOARCH=amd64 go build -ldflags "-s -w" -o ../my-hack .
   ```

4. Write the service in `src/`.

For a no-binary hack (a shell script or udev rules), set `"binary": ""` and
provide a `service.initd` template instead.

## Test the hack on the device

1. Build the binary with `make`.
2. Copy the binary and `hack.json` to `/data/push-hack/hacks/my-hack/` on
   the Push.
3. Start the binary over SSH, in the foreground.

A small `scripts/deploy.sh` that does these three steps saves time.

For local testing, put any free port 7711 or higher in `hack.json`. The
range 7701-7710 is reserved for the framework: 7701 is push-manager, and
7702 is push-catalog. When a user installs the hack through
`push-catalog`, the catalog assigns a port and overwrites this value.

## A hack that uses Push's screen, buttons and pads

If your hack takes over Push's whole surface (as Stacks does), make
it an app of Home, push-manager's switcher. Users open Home with
Shift + Help (or by holding Help) and pick your hack there, and press
Help to go back to Live.
Do not give your hack a button combination of its own: every hack sees
every press, so two combinations can collide. Do not use Help in your
hack either: push-manager takes it while your hack owns the surface.

1. Add a `surface` hook to `hack.json`:

   ```json
   "surface": { "label": "MYHACK", "color": "violet" }
   ```

   `label` is ASCII, at most 7 letters. `color` is a Push palette name.
   If your hack is another view of Live's clips, add `"session_button": true`:
   Push's Session button then goes round between Live's clips and your hack.
2. Set `pmclient.Client.App` to your hack's id, and call `RunSurface`. Draw
   and react to presses only between `OnFocus` and `OnBlur`. Send frames
   with `Push` (it uses `PushFrame` and falls back to `PushImage` on an older push-manager).
3. Send your card's two status lines with `SurfaceStatus` when they change.
4. If your hack has its own "back to Live" button, call
   `SurfaceLeave("live")`.

push-manager switches the display and the MIDI intercept for you. Pass the
buttons that Live should keep (such as Play and Record) to `RunSurface`.
If your hack stops while it owns the surface, push-manager shows Home and
says so. See push-manager's README, "Home", for the details.

## A hack with a web page

The page of your hack cannot change anything in push-manager directly. It is
on another port, so push-manager answers 403 to its `POST`, `PUT` and
`DELETE` requests. Let the page call your hack's own server, and let the
server call push-manager (`core/pmclient`). Do not copy the browser's
`Origin` or `Sec-Fetch-Site` header into that call. A link to push-manager's
page works.

## Publish the hack

Add a release workflow, cut a release, and add an entry to
`catalog/catalog.json`. See [`catalog/PUBLISHING.md`](../catalog/PUBLISHING.md)
for each step.

## Core shared library

Before you hand-roll ALSA MIDI, HTTP boilerplate, or SSE for a new hack,
look in `core/`. It is a shared Go module with these pieces:

- Push 3 constants (`core/push3`).
- Image drawing (`core/gfx`) and on-screen widgets (`core/gfx/widgets`).
- The display shm codec (`core/display`).
- HTTP middleware (`core/httpx`).
- Configuration loading (`core/hackcfg`).
- SSE broadcasting (`core/sse`).
- An HTTP client for the display and tempo API of push-manager (`core/pmclient`).
- The ALSA sequencer layer (`core/alsaseq`). It opens a port, sends and
  receives MIDI, and lists devices, with no direct ioctl calls.

See [`core/README.md`](../core/README.md).

Pin `core` to the newest `core/vX.Y.Z` tag in `src/go.mod`. Do not use a
`replace` line, but for the case below:

```
require github.com/federico-pepe/ableton-push-hack/core v0.3.0
```

To get a newer `core` version later, run this command in `src/`:

```bash
go get github.com/federico-pepe/ableton-push-hack/core@vX.Y.Z && go mod tidy
```

These versions come from the original project's repository. The module path
stays as it is, so your hack works with the original and with this software.
Only if you need something that is new in **our** `core`, add one line to
`src/go.mod`, with the `REPO` of [`brand.env`](../brand.env):

```
replace github.com/federico-pepe/ableton-push-hack/core => github.com/OWNER/REPO/core vX.Y.Z
```

The `import` lines stay the same. What hacks can rely on is in
[contract.md](contract.md).

## In Rust

An add-on can also be a Rust program. Three crates of this repo take the place of `core/`: `push-app` (Home, the
buttons and lights, Live), `push-draw` (drawing) and `push-midi` (MIDI). `hack.json`, ports, web pages and what Home
does stay the same. The Rust crates can do less than `core/` for now: the list is in the README of `push-app`.

1. Name all three in `Cargo.toml`, with the same commit of this repo:

   ```toml
   [dependencies]
   push-app = { git = "https://github.com/OWNER/REPO", rev = "COMMIT" }
   push-draw = { git = "https://github.com/OWNER/REPO", rev = "COMMIT" }
   push-midi = { git = "https://github.com/OWNER/REPO", rev = "COMMIT" }
   ```

   `OWNER/REPO` is the `REPO` of [`brand.env`](../brand.env). There are no tags for the crates. To get a newer version,
   put a newer commit in all three lines. An add-on that talks to Live also needs
   `serde_json = { version = "1", default-features = false, features = ["std"] }`.
2. Start from [`crates/push-app/examples/smallest.rs`](../crates/push-app/examples/smallest.rs): a whole add-on in 60
   lines. Set `id` to the `id` in your `hack.json`, and add the `surface` part there.
3. Build for the target `x86_64-unknown-linux-musl`, so the program needs no library of the Push.

The rest is in [`crates/push-app/README.md`](../crates/push-app/README.md).

## Talking to Live

A hack that needs Live (tempo, clips, devices, the selection) uses the PushHack Remote Script. It ships with this software. Connect to `127.0.0.1:7704`, send `hello`, then ask for data or subscribe to topics. Do not ship your own Remote Script. See [pushhack-remote-script.md](pushhack-remote-script.md).

## Playing audio

A hack that makes sound must not open the loopback card itself. ALSA lets only one process write to it, so two such hacks cannot run together.
Use `core/audiobus` instead: call `audiobus.Open(audiobus.SocketPath(audiobus.DefaultDir), "<your hack name>", pair)`, then `Write` one block of stereo `float32` per period.
The service push-audio-loopback takes your audio. Read the rate and the block size from `Client.Format()`, and read it again when `Generation()` changes.

The service has two outputs. In **Link** mode (the default) your hack is its own Link Audio channel, named after the hack, and Live keeps the sound card of the Push as its output.
In **Virtual Audio Interface** mode the service adds your audio to the audio of the other hacks and writes the loopback card. You write the same code for both.
In Link mode the pair number has no meaning, so do not show a pair control to the user. Tell the user to turn on Link and Link Audio in Live, and to give an audio track the input `PushHack`.
If no service runs, a hack can still open `hw:PHVAudio,1,0` itself.

If your hack renders audio, keep calling the render function while the bus is not connected. `Write` drops the audio and sleeps one block then, so your sequencer stays on time.
A hack that stops rendering drifts against the clock of Live after a restart of the service.

**Audio inputs.** A hack that records audio calls `audiobus.OpenWithInputs(sock, "<name>", -1, []string{"<input>"})` and then `Client.Read(i, buf)` once for each period.
The user connects a Link channel (a track of Live, Main, another hack) to the input in the matrix on the web page of the service. Until then `Read` gives silence. The inputs are 44100 Hz stereo.
The design and a worked example are in [audio-bus.md](audio-bus.md).
