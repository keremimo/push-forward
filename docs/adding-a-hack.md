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

3. Create a `Cargo.toml` with the shared crates of this repo, all with the same commit:

   ```toml
   [dependencies]
   push-app = { git = "https://github.com/OWNER/REPO", rev = "COMMIT" }
   push-draw = { git = "https://github.com/OWNER/REPO", rev = "COMMIT" }
   push-midi = { git = "https://github.com/OWNER/REPO", rev = "COMMIT" }
   ```

   `OWNER/REPO` is the `REPO` of [`brand.env`](../brand.env). There are no tags for the crates. To get a newer version,
   put a newer commit in all lines. An add-on that talks to Live or has a web page also needs
   `serde_json = { version = "1", default-features = false, features = ["std"] }`.

4. Start from [`crates/push-app/examples/smallest.rs`](../crates/push-app/examples/smallest.rs): a whole add-on in 60
   lines. Set `id` to the `id` in your `hack.json`.

5. Build for the target `x86_64-unknown-linux-musl`, so the program needs no library of the Push:

   ```bash
   cargo build --release --target x86_64-unknown-linux-musl
   ```

| Crate | What for |
|---|---|
| [`push-app`](../crates/push-app/README.md) | Home, buttons and lights, Live, settings, a web page, harmony with other add-ons |
| `push-draw` | Drawing: texts, lists, knobs, colours |
| `push-midi` | MIDI ports: play notes, hear notes and Live's clock |
| `push-map` | Numbers and names of the controls of Push 2 and Push 3. `push_midi::buttons` has the numbers too |
| [`push-device`](../crates/push-device/README.md) | Your instruments and effects as devices in Live |

Another language is possible too. The interfaces are HTTP and files: [contract.md](contract.md) lists what stays.
Add-ons in Go use `core` of the original project. It is not in this repository any more.

For a no-binary hack (a shell script or udev rules), set `"binary": ""` and
provide a `service.initd` template instead.

## Test the hack on the device

1. Build the binary.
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
2. Call `push_app::run`. Your `App` hears `Focus` when it gets the screen and
   `Blur` when it loses it. Draw with `Out::frame`.
3. Send your card's two status lines with `Out::card` when they change.
4. If your hack has its own "back to Live" button, call
   `Out::leave(To::Live)`.

A hack can also be the one that shows a plugin's own window on the Push:
`"plugin_view": true` in `surface`. It then has no card in Home, and gets
the screen when the user presses Device View a second time on a plugin.
See [push-app's README](../crates/push-app/README.md), "A plugin's window".

push-manager switches the display and the MIDI intercept for you. Pass the
buttons that Live should keep (such as Play and Record) in `Config::pass`.
If your hack stops while it owns the surface, push-manager shows Home and
says so. If Push Display is missing or this start of Push left it out, no picture shows: the log of your hack has a line that starts with `screen:`. See push-manager's README, "Home", for the details.

## A hack with a web page

Add `"web_ui": { "label": "My Hack", "path": "/" }` to `hack.json`, and answer the requests in `App::web`
([push-app's README](../crates/push-app/README.md), "A web page"). Push Manager then has a link to it.

The page of your hack cannot change anything in push-manager directly. It is
on another port, so push-manager answers 403 to its `POST`, `PUT` and
`DELETE` requests. Let the page call your hack's own server, and let the
server call push-manager. Do not copy the browser's
`Origin` or `Sec-Fetch-Site` header into that call. A link to push-manager's
page works.

## Publish the hack

Add a release workflow, cut a release, and add an entry to
`catalog/catalog.json`. See [`catalog/PUBLISHING.md`](../catalog/PUBLISHING.md)
for each step.

## Talking to Live

A hack that needs Live (tempo, clips, devices, the selection) uses the PushHack Remote Script. It ships with this software. Connect to `127.0.0.1:7704`, send `hello`, then ask for data or subscribe to topics. Do not ship your own Remote Script. See [pushhack-remote-script.md](pushhack-remote-script.md).

## Playing audio

A hack that makes sound shows its instruments or effects to Live as devices: [live-devices.md](live-devices.md). The
sound then goes through Live's track, with Live's mixer and effects behind it.

Older hacks in Go send their sound to the service push-audio-loopback instead, over the audio bus. The shared crates have
no part for that. How it works, also byte by byte: [audio-bus.md](audio-bus.md).
